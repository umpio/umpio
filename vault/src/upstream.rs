//! The vault's own requests out: token mints at GitHub's API and at Microsoft Entra ID, each
//! going out as the env's gate goes (its CAs, its company proxy). Over HTTPS only;
//! `test-hooks` builds also reach the integration tests' plain-HTTP servers.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use rustls_pki_types::ServerName;
use shared::proxy::{Lookup, Route, UpstreamProxy, authority};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

/// How an env reaches the outside, as its gate does: the CAs it trusts besides the public
/// roots, by host pattern (`Policy::upstream_cas`), and the company proxy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Upstream {
    pub cas: BTreeMap<String, String>,
    pub proxy: Option<UpstreamProxy>,
}

/// One mint's way out: the public roots, the env's [`Upstream`], and the
/// `Proxy-Authorization` of the proxy's login.
#[derive(Clone)]
pub struct Way {
    pub roots: Arc<rustls::ClientConfig>,
    pub upstream: Arc<Upstream>,
    pub login: Option<Zeroizing<String>>,
}

/// How long a name is looked up here before a mint through the company proxy goes by name.
const LOOKUP_BESIDE_PROXY: Duration = Duration::from_secs(3);

impl Way {
    pub fn direct(roots: Arc<rustls::ClientConfig>) -> Self {
        Way {
            roots,
            upstream: Arc::default(),
            login: None,
        }
    }

    /// The public roots and every CA the env trusts for `host`.
    fn tls_for(&self, host: &str) -> Result<Arc<rustls::ClientConfig>> {
        let pems: String = self
            .upstream
            .cas
            .iter()
            .filter(|(key, _)| shared::host::host_matches(key, host))
            .map(|(_, pem)| pem.as_str())
            .collect();
        if pems.is_empty() {
            return Ok(self.roots.clone());
        }
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        for cert in rustls_pki_types::pem::PemObject::pem_slice_iter(pems.as_bytes()) {
            let cert: rustls_pki_types::CertificateDer<'static> = cert?;
            roots.add(cert)?;
        }
        let mut tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(tls))
    }

    /// A connection towards `host:port`: direct, or a tunnel the company proxy opened, chosen
    /// as the gate chooses (`shared::proxy`).
    async fn open(&self, host: &str, port: u16) -> Result<TcpStream> {
        let Some(proxy) = self
            .upstream
            .proxy
            .as_ref()
            .filter(|p| !p.direct_by_name(host))
        else {
            return Ok(TcpStream::connect((host, port)).await?);
        };
        let found = found_here(host, port).await;
        let lookup = match &found {
            Some(ips) => Lookup::Found(ips),
            None => Lookup::None,
        };
        let target = match proxy.route(host, lookup).map_err(|u| anyhow!(u.0))? {
            Route::Direct => return Ok(TcpStream::connect((host, port)).await?),
            Route::ByName => authority(host, port),
            Route::ByAddress => {
                let mut ips = found.unwrap_or_default();
                ips.sort_by_key(IpAddr::is_ipv6);
                let ip = ips.first().context("no address")?;
                SocketAddr::new(*ip, port).to_string()
            }
        };
        let at = proxy.authority();
        let mut io = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .with_context(|| format!("the company proxy {at}"))?;
        let login = self.login.as_ref().map(|l| l.as_str());
        let rest = shared::proxy::handshake(&mut io, &target, login, TIMEOUT)
            .await
            .map_err(|e| anyhow!(e.message(&at, &target)))?;
        if !rest.is_empty() {
            bail!("the company proxy {at} sent bytes of its own into the tunnel to {target}");
        }
        Ok(io)
    }
}

/// The addresses `host` resolves to here, if the resolver answers in time.
async fn found_here(host: &str, port: u16) -> Option<Vec<IpAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(vec![ip]);
    }
    let found = tokio::time::timeout(LOOKUP_BESIDE_PROXY, tokio::net::lookup_host((host, port)))
        .await
        .ok()?
        .ok()?;
    let ips: Vec<IpAddr> = found.map(|a| a.ip()).collect();
    (!ips.is_empty()).then_some(ips)
}

/// The longest a mint may take, from connecting to the answer's last byte. A token endpoint
/// answers in a second or two; the gate waits 20 s for the vault, so a mint ends first and its
/// error reaches the request.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The most of an answer the vault reads: a token response is a few KiB.
const MAX_BODY: usize = 64 << 10;

/// POST `body` (of `content_type`) to `url` with `headers`, the way `way` says; the status and
/// body of the answer.
pub async fn post(
    way: &Way,
    url: &str,
    headers: &[(&str, &str)],
    content_type: &str,
    body: impl Into<Zeroizing<String>>,
) -> Result<(u16, Zeroizing<String>)> {
    post_within(TIMEOUT, way, url, headers, content_type, body.into()).await
}

async fn post_within(
    limit: Duration,
    way: &Way,
    url: &str,
    headers: &[(&str, &str)],
    content_type: &str,
    body: Zeroizing<String>,
) -> Result<(u16, Zeroizing<String>)> {
    let uri: http::Uri = url.parse().context("token endpoint url")?;
    let host = uri
        .host()
        .context("token endpoint url has no host")?
        .to_string();
    tokio::time::timeout(limit, send(way, &uri, &host, headers, content_type, body))
        .await
        .map_err(|_| anyhow!("{host} gave no answer within {} s", limit.as_secs()))?
}

async fn send(
    way: &Way,
    uri: &http::Uri,
    host: &str,
    headers: &[(&str, &str)],
    content_type: &str,
    body: Zeroizing<String>,
) -> Result<(u16, Zeroizing<String>)> {
    let https = require_https(uri, cfg!(any(test, feature = "test-hooks")))?;
    let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
    let tcp = way.open(host, port).await?;
    let mut req = http::Request::post(uri.path())
        .header(http::header::HOST, host)
        .header(http::header::USER_AGENT, shared::identity::VAULT_BIN)
        .header(http::header::CONTENT_TYPE, content_type);
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let req = req.body(Full::new(bytes::Bytes::copy_from_slice(body.as_bytes())))?;
    let resp = if https {
        let name = ServerName::try_from(host.to_string())?;
        let stream = tokio_rustls::TlsConnector::from(way.tls_for(host)?)
            .connect(name, tcp)
            .await?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(conn);
        sender.send_request(req).await?
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp)).await?;
        tokio::spawn(conn);
        sender.send_request(req).await?
    };
    let status = resp.status().as_u16();
    let mut resp_body = Limited::new(resp.into_body(), MAX_BODY);
    // Room for the whole capped body up front, so the buffer never moves and leaves an unwiped
    // copy of the token behind.
    let mut out = Zeroizing::new(Vec::with_capacity(MAX_BODY));
    while let Some(frame_res) = resp_body.frame().await {
        let frame = frame_res
            .map_err(|e| anyhow!("reading {host}'s answer (at most {MAX_BODY} bytes): {e}"))?;
        if let Ok(data) = frame.into_data() {
            out.extend_from_slice(&data);
        }
    }
    match String::from_utf8(std::mem::take(&mut *out)) {
        Ok(s) => Ok((status, Zeroizing::new(s))),
        Err(e) => {
            let why = e.utf8_error();
            drop(Zeroizing::new(e.into_bytes()));
            bail!("response from {host} is not valid UTF-8: {why}")
        }
    }
}

/// Whether `uri` is reached over TLS: anything but `http`. Plain HTTP only where
/// `plain_allowed` (the tests' local servers).
fn require_https(uri: &http::Uri, plain_allowed: bool) -> Result<bool> {
    let https = uri.scheme_str() != Some("http");
    if !https && !plain_allowed {
        bail!("tokens are minted over https only");
    }
    Ok(https)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// A server that reads one request and answers `head` and then `body_len` bytes, or
    /// nothing at all.
    async fn server(answer: Option<(&'static str, usize)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            match answer {
                Some((head, len)) => {
                    let _ = s.write_all(head.as_bytes()).await;
                    let _ = s.write_all(&vec![b'a'; len]).await;
                }
                None => tokio::time::sleep(Duration::from_secs(60)).await,
            }
        });
        format!("http://{addr}/token")
    }

    async fn post_to(url: &str, limit: Duration) -> Result<(u16, Zeroizing<String>)> {
        let way = Way::direct(Arc::new(crate::state::client_tls()));
        post_within(
            limit,
            &way,
            url,
            &[],
            "text/plain",
            Zeroizing::new("x".into()),
        )
        .await
    }

    #[test]
    fn tokens_are_minted_over_https_only() {
        let uri = |s: &str| s.parse::<http::Uri>().unwrap();
        let e = require_https(&uri("http://login.microsoftonline.com/t"), false).unwrap_err();
        assert!(e.to_string().contains("https only"), "{e}");
        assert!(require_https(&uri("https://api.github.com/app"), false).unwrap());
        assert!(!require_https(&uri("http://127.0.0.1:1/token"), true).unwrap());
    }

    #[tokio::test]
    async fn an_answer_is_capped_in_size_and_time() {
        let ok = server(Some(("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n", 2))).await;
        let (status, body) = post_to(&ok, TIMEOUT).await.unwrap();
        assert_eq!((status, body.as_str()), (200, "aa"));

        let len = MAX_BODY + 1;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n").leak();
        let big = server(Some((head, len))).await;
        let e = post_to(&big, TIMEOUT).await.unwrap_err().to_string();
        assert!(e.contains("at most 65536 bytes"), "{e}");

        let silent = server(None).await;
        let started = std::time::Instant::now();
        let e = post_to(&silent, Duration::from_millis(300))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("gave no answer"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
