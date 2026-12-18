//! A tunnel through the company proxy, as setup and `doctor --network` try one: whether the
//! proxy opens it, which login it wants, and whether it reads TLS, signing what it passes with
//! a CA of the company's, which envs trust only once config.toml's `cas` names it.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use shared::proxy::{ProxyError, UpstreamProxy, connect_request, parse_answer};
use zeroize::Zeroizing;

use crate::baseline::Baseline;
use crate::config::GlobalConfig;
use crate::trust::Cert;

/// What the tunnel asks for: where umpio's images come from, so setup and doctor reach no one
/// they don't already.
pub const TARGET: &str = "ghcr.io";

const DIAL: Duration = Duration::from_secs(5);
const READ: Duration = Duration::from_secs(10);
/// The most the probe takes before and after reading a password, a slow lookup of the proxy's
/// name included; the read (which may wait for a person) isn't timed.
const ALL: Duration = Duration::from_secs(25);

/// What a tunnel through the proxy to [`TARGET`] met.
#[derive(Debug)]
pub enum Met {
    /// A certificate a public root vouches for: the proxy passes TLS unread.
    Public,
    /// Another one: the proxy reads TLS.
    Inspected(Inspection),
    /// The proxy didn't open the tunnel.
    Refused(ProxyError),
    /// It wants the Basic login config.toml holds, whose password didn't read: why.
    Unread(String),
    /// No proxy answered: why.
    Unanswered(String),
    /// The tunnel opened and no TLS came through it: why.
    NoTls(String),
}

/// Who signs what an inspecting proxy passes.
#[derive(Debug)]
pub struct Inspection {
    /// The issuer its last certificate names.
    pub issuer: String,
    /// The root of this machine's that vouches for it, if one does.
    pub root: Option<Cert>,
    /// Whether envs trust that root (config.toml's or the baseline's `cas` holds it).
    pub trusted: bool,
}

/// A tunnel through `route` to [`TARGET`], given config.toml's login where the proxy asks for
/// Basic (only then is its password read), and an inspecting proxy's signer looked for among
/// the roots this machine and the `cas` files trust.
pub fn probe(route: &UpstreamProxy, global: &GlobalConfig, baseline: &Baseline) -> Met {
    let login = global.proxy.as_ref().and_then(|p| p.login.clone());
    let cas = cas_files(global, baseline);
    let host = route.host.clone();
    let port = route.port;
    let has_login = login.is_some();
    bounded(
        ALL,
        move |basic| {
            let ask = Ask {
                host: &host,
                port,
                target: TARGET,
                basic: has_login.then_some(basic),
                public: Arc::new(public_roots()),
            };
            meet(&ask, |chain| {
                let mut candidates = crate::trust::machine_roots();
                candidates.extend(cas.iter().flat_map(|(_, c)| c.iter().cloned()));
                let trusted: BTreeSet<String> = cas
                    .iter()
                    .flat_map(|(_, c)| c.iter().map(|c| c.sha256.clone()))
                    .collect();
                inspection(chain, TARGET, &candidates, &trusted)
            })
        },
        || {
            let l = login.as_ref().ok_or_else(|| anyhow!("no login"))?;
            let password = Zeroizing::new(crate::secrets::resolve(global, &l.password)?);
            Ok(shared::proxy::basic(&l.username, &password))
        },
    )
}

/// `work` on a thread of its own, given a way to ask for the login that `read` answers here:
/// what comes before and after a read is bounded by `all`, the read (which may wait for a
/// person) isn't.
fn bounded(
    all: Duration,
    work: impl FnOnce(&dyn Fn() -> Result<Zeroizing<String>>) -> Met + Send + 'static,
    read: impl Fn() -> Result<Zeroizing<String>>,
) -> Met {
    use std::sync::mpsc::channel;
    /// What the thread says: it wants the login, or what it met.
    enum Said {
        Login,
        Met(Met),
    }
    let (tx, rx) = channel();
    let (auth_tx, auth_rx) = channel::<Result<Zeroizing<String>>>();
    std::thread::spawn(move || {
        let asks = tx.clone();
        let login = move || -> Result<Zeroizing<String>> {
            asks.send(Said::Login)?;
            auth_rx.recv()?
        };
        let _ = tx.send(Said::Met(work(&login)));
    });
    loop {
        match rx.recv_timeout(all) {
            Ok(Said::Met(met)) => return met,
            Ok(Said::Login) => {
                let _ = auth_tx.send(read());
            }
            Err(_) => {
                return Met::Unanswered(format!("no answer in {} seconds", all.as_secs()));
            }
        }
    }
}

/// The certificates of each CA file envs trust for every host: the baseline's, then
/// config.toml's; a file that doesn't read holds none.
pub fn cas_files(global: &GlobalConfig, baseline: &Baseline) -> Vec<(String, Vec<Cert>)> {
    baseline
        .cas
        .iter()
        .chain(&global.cas)
        .map(|f| {
            let certs = crate::compile::ca_file("cas", f)
                .ok()
                .and_then(|t| crate::trust::certs(&t).ok())
                .unwrap_or_default();
            (f.clone(), certs)
        })
        .collect()
}

fn public_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

/// One probe's inputs.
struct Ask<'a> {
    /// The proxy as the gate names it.
    host: &'a str,
    port: u16,
    target: &'a str,
    /// The `Proxy-Authorization` of a Basic login.
    basic: Option<&'a dyn Fn() -> Result<Zeroizing<String>>>,
    public: Arc<RootCertStore>,
}

/// The tunnel `ask` describes, and `judge` of the chain an inspecting proxy showed.
fn meet(ask: &Ask, judge: impl FnOnce(&[CertificateDer<'static>]) -> Inspection) -> Met {
    let target = format!("{}:443", ask.target);
    let first = tunnel(ask, &target, None);
    let wants_basic = matches!(&first, Ok(Err(ProxyError::Login { schemes, .. }))
        if schemes.iter().any(|s| s.eq_ignore_ascii_case("basic")));
    let opened = match ask.basic {
        Some(basic) if wants_basic => match basic() {
            Ok(auth) => tunnel(ask, &target, Some(auth.as_str())),
            Err(e) => return Met::Unread(format!("{e:#}")),
        },
        _ => first,
    };
    let mut tcp = match opened {
        Ok(Ok(tcp)) => tcp,
        Ok(Err(e)) => return Met::Refused(e),
        Err(why) => return Met::Unanswered(why),
    };
    let seen = Arc::new(Recorder {
        public: match WebPkiServerVerifier::builder_with_provider(
            ask.public.clone(),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        {
            Ok(v) => v,
            Err(e) => return Met::NoTls(e.to_string()),
        },
        chain: Mutex::new(None),
    });
    let shaken = handshake(&mut tcp, ask.target, seen.clone());
    let Some((chain, public)) = seen.chain.lock().ok().and_then(|mut c| c.take()) else {
        return Met::NoTls(shaken.err().unwrap_or_else(|| "no certificate came".into()));
    };
    if public {
        Met::Public
    } else {
        Met::Inspected(judge(&chain))
    }
}

/// A connection to the proxy whose CONNECT to `target` it answered: the stream once it opened
/// the tunnel, or its refusal; `Err` where no proxy answered.
fn tunnel(
    ask: &Ask,
    target: &str,
    auth: Option<&str>,
) -> Result<Result<TcpStream, ProxyError>, String> {
    let mut tcp = dial(ask.host, ask.port)?;
    tcp.write_all(&connect_request(target, auth))
        .map_err(|e| e.to_string())?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    // A byte at a time: what follows the head is the tunnel's.
    let answer = loop {
        match tcp.read(&mut byte) {
            Ok(0) => {
                return Ok(Err(ProxyError::Broken(
                    "it closed the connection without an answer".into(),
                )));
            }
            Ok(_) => head.push(byte[0]),
            Err(e) => return Err(e.to_string()),
        }
        match parse_answer(&head) {
            Ok(Some(a)) => break a,
            Ok(None) => {}
            Err(why) => return Ok(Err(ProxyError::Broken(why))),
        }
    };
    Ok(
        match ProxyError::of(
            answer.status,
            &answer.reason,
            answer.schemes,
            auth.is_some(),
        ) {
            None => Ok(tcp),
            Some(e) => Err(e),
        },
    )
}

/// A connection to the proxy, this machine's loopback where it is [`shared::THIS_MACHINE`].
fn dial(host: &str, port: u16) -> Result<TcpStream, String> {
    let name = if host == shared::THIS_MACHINE {
        "localhost"
    } else {
        host.trim_start_matches('[').trim_end_matches(']')
    };
    let addrs = (name, port)
        .to_socket_addrs()
        .map_err(|e| format!("{name} doesn't resolve here ({e})"))?;
    let mut last = format!("{name} resolves to no address");
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, DIAL) {
            Ok(tcp) => {
                let _ = tcp.set_read_timeout(Some(READ));
                let _ = tcp.set_write_timeout(Some(READ));
                return Ok(tcp);
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// TLS to `name` over `tcp` until `seen` judged the certificate it met.
fn handshake(tcp: &mut TcpStream, name: &str, seen: Arc<Recorder>) -> Result<(), String> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .dangerous()
    .with_custom_certificate_verifier(seen)
    .with_no_client_auth();
    let server = ServerName::try_from(name.to_string()).map_err(|e| e.to_string())?;
    let mut conn =
        rustls::ClientConnection::new(Arc::new(config), server).map_err(|e| e.to_string())?;
    while conn.is_handshaking() {
        conn.complete_io(tcp).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The public roots' verdict on a server's chain, with the chain kept.
#[derive(Debug)]
struct Recorder {
    public: Arc<WebPkiServerVerifier>,
    /// The chain the server showed, and whether a public root vouched for it.
    chain: Mutex<Option<(Vec<CertificateDer<'static>>, bool)>>,
}

impl ServerCertVerifier for Recorder {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let verdict = self.public.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        let chain = std::iter::once(end_entity)
            .chain(intermediates)
            .map(|c| c.clone().into_owned())
            .collect();
        if let Ok(mut c) = self.chain.lock() {
            *c = Some((chain, verdict.is_ok()));
        }
        verdict
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.public.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.public.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.public.supported_verify_schemes()
    }
}

/// Who signed `chain`, shown for `name`: its last certificate's issuer, and the first of
/// `candidates` that vouches for it, trusted where `trusted` holds its SHA-256.
fn inspection(
    chain: &[CertificateDer<'static>],
    name: &str,
    candidates: &[Cert],
    trusted: &BTreeSet<String>,
) -> Inspection {
    let issuer = chain
        .last()
        .and_then(|c| x509_parser::parse_x509_certificate(c).ok())
        .map(|(_, c)| {
            c.issuer()
                .iter_common_name()
                .next()
                .and_then(|cn| cn.as_str().ok())
                .map_or_else(|| c.issuer().to_string(), str::to_string)
        })
        .unwrap_or_else(|| "an unreadable certificate".into());
    let root = candidates.iter().find(|c| vouches(c, chain, name)).cloned();
    let trusted = root.as_ref().is_some_and(|r| trusted.contains(&r.sha256));
    Inspection {
        issuer,
        root,
        trusted,
    }
}

/// Whether `root` alone, as the anchor, vouches for `chain` shown for `name`.
fn vouches(root: &Cert, chain: &[CertificateDer<'static>], name: &str) -> bool {
    let (Some(leaf), Ok(der), Ok(server)) = (
        chain.first(),
        CertificateDer::from_pem_slice(root.pem.as_bytes()),
        ServerName::try_from(name.to_string()),
    ) else {
        return false;
    };
    let mut roots = RootCertStore::empty();
    if roots.add(der).is_err() {
        return false;
    }
    WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(rustls::crypto::ring::default_provider()),
    )
    .build()
    .is_ok_and(|v| {
        v.verify_server_cert(leaf, &chain[1..], &server, &[], UnixTime::now())
            .is_ok()
    })
}

/// What a probe through `proxy` met, as a line of people's, and whether envs can go through
/// it.
pub fn said(proxy: &str, met: &Met) -> (bool, String) {
    let target = format!("{TARGET}:443");
    match met {
        Met::Public => (
            true,
            format!("a tunnel through {proxy} to {target} works, its TLS unread"),
        ),
        Met::Inspected(Inspection {
            root: Some(root),
            trusted: true,
            ..
        }) => (
            true,
            format!(
                "{proxy} inspects TLS, signing with {}, which envs trust",
                root.named()
            ),
        ),
        Met::Inspected(Inspection {
            root: Some(root), ..
        }) => (
            false,
            format!(
                "{proxy} INSPECTS TLS, signing with {}, which this machine trusts and envs \
                 don't; `umpio setup` offers it",
                root.named()
            ),
        ),
        Met::Inspected(Inspection { issuer, .. }) => (
            false,
            format!(
                "{proxy} INSPECTS TLS, signing as {}, which no CA this machine trusts vouches \
                 for: envs reach nothing through it until config.toml's `cas` names that CA's \
                 file ({})",
                crate::text::display(issuer),
                super::GUIDE
            ),
        ),
        Met::Refused(e @ ProxyError::Login { schemes, .. }) => {
            let basic = schemes.iter().any(|s| s.eq_ignore_ascii_case("basic"));
            let mut line = e.message(proxy, &target);
            if !basic && !schemes.is_empty() {
                line.push_str(&format!(" ({})", super::GUIDE));
            }
            (false, line)
        }
        Met::Refused(e @ ProxyError::Broken(_)) => (false, e.message(proxy, &target)),
        // Its policy on one host: envs may well reach others.
        Met::Refused(e) => (true, e.message(proxy, &target)),
        Met::Unread(why) => (
            false,
            format!(
                "the company proxy {proxy} wants its login, whose password didn't read ({}); \
                 `umpio proxy login` sets it",
                crate::text::display(why)
            ),
        ),
        Met::Unanswered(why) => (
            false,
            format!(
                "the company proxy {proxy} didn't answer ({}): envs reach nothing through it \
                 until it does",
                crate::text::display(why)
            ),
        ),
        Met::NoTls(why) => (
            false,
            format!(
                "a tunnel through {proxy} to {target} carried no TLS ({})",
                crate::text::display(why)
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A CA and a certificate for `name` it signs.
    struct Pki {
        ca: Cert,
        leaf: CertificateDer<'static>,
        key: rustls::pki_types::PrivateKeyDer<'static>,
    }

    fn pki(name: &str) -> Pki {
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Corp Inspection CA");
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca = params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(params, ca_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec![name.into()])
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        Pki {
            ca: crate::trust::certs(&ca.pem()).unwrap().remove(0),
            leaf: leaf.der().clone(),
            key: rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap(),
        }
    }

    /// A proxy on this machine answering each connection with the next of `answers`; after
    /// a 200 it speaks TLS as `pki`'s leaf, if given. What each CONNECT carried, as sent.
    fn proxy(answers: Vec<&'static str>, pki: Option<Pki>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let tls = pki.map(|p| {
            Arc::new(
                rustls::ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![p.leaf], p.key)
                .unwrap(),
            )
        });
        std::thread::spawn(move || {
            for (answer, conn) in answers.into_iter().zip(listener.incoming()) {
                let mut conn = conn.unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && conn.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
                conn.write_all(answer.as_bytes()).unwrap();
                if answer.starts_with("HTTP/1.1 200")
                    && let Some(tls) = &tls
                {
                    let mut server = rustls::ServerConnection::new(tls.clone()).unwrap();
                    while server.is_handshaking() {
                        if server.complete_io(&mut conn).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        (port, asked)
    }

    fn ask<'a>(port: u16, basic: Option<&'a dyn Fn() -> Result<Zeroizing<String>>>) -> Ask<'a> {
        Ask {
            host: shared::THIS_MACHINE,
            port,
            target: "ghcr.io",
            basic,
            public: Arc::new(public_roots()),
        }
    }

    const OPENED: &str = "HTTP/1.1 200 Connection established\r\n\r\n";

    #[test]
    fn an_inspecting_proxy_is_told_by_its_signer_and_found_among_the_roots_trusted_here() {
        let p = pki("ghcr.io");
        let ca = p.ca.clone();
        let (port, asked) = proxy(vec![OPENED], Some(p));
        let met = meet(&ask(port, None), |chain| {
            inspection(
                chain,
                "ghcr.io",
                std::slice::from_ref(&ca),
                &BTreeSet::new(),
            )
        });
        let Met::Inspected(i) = &met else {
            panic!("{met:?}")
        };
        assert_eq!(i.issuer, "Corp Inspection CA");
        assert_eq!(i.root.as_ref().map(|r| &r.sha256), Some(&ca.sha256));
        assert!(!i.trusted);
        let (ok, line) = said("host.docker.internal:3128", &met);
        assert!(!ok && line.contains("`umpio setup` offers it"), "{line}");
        assert!(asked.lock().unwrap()[0].starts_with("CONNECT ghcr.io:443 HTTP/1.1\r\n"));

        // Signed by a CA nothing here trusts, it fails; by one `cas` holds, it passes.
        let trusted = BTreeSet::from([ca.sha256.clone()]);
        let p = pki("ghcr.io");
        let (port, _) = proxy(vec![OPENED], Some(p));
        let met = meet(&ask(port, None), |chain| {
            inspection(chain, "ghcr.io", std::slice::from_ref(&ca), &trusted)
        });
        let (ok, line) = said("proxy:3128", &met);
        assert!(
            !ok && line.contains("INSPECTS TLS, signing as Corp Inspection CA"),
            "{line}"
        );
        assert!(line.contains("`cas`"), "{line}");

        let p = pki("ghcr.io");
        let own = p.ca.clone();
        let (port, _) = proxy(vec![OPENED], Some(p));
        let met = meet(&ask(port, None), |chain| {
            inspection(
                chain,
                "ghcr.io",
                &[ca.clone(), own.clone()],
                &BTreeSet::from([own.sha256.clone()]),
            )
        });
        let (ok, line) = said("proxy:3128", &met);
        assert!(ok && line.contains("which envs trust"), "{line}");
    }

    #[test]
    fn a_chain_a_public_root_vouches_for_passes_unread() {
        let p = pki("ghcr.io");
        let mut public = RootCertStore::empty();
        public
            .add(CertificateDer::from_pem_slice(p.ca.pem.as_bytes()).unwrap())
            .unwrap();
        let (port, _) = proxy(vec![OPENED], Some(p));
        let mut a = ask(port, None);
        a.public = Arc::new(public);
        let met = meet(&a, |_| panic!("judged a public chain"));
        assert!(matches!(met, Met::Public), "{met:?}");
        assert!(said("p:1", &met).0);
    }

    #[test]
    fn a_basic_login_is_read_only_when_asked_for_and_other_schemes_name_px() {
        let wants_basic = "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: \
                           Basic realm=\"corp\"\r\nContent-Length: 0\r\n\r\n";
        let p = pki("ghcr.io");
        let ca = p.ca.clone();
        let (port, asked) = proxy(vec![wants_basic, OPENED], Some(p));
        let read = std::cell::Cell::new(0);
        let basic = || -> Result<Zeroizing<String>> {
            read.set(read.get() + 1);
            Ok(shared::proxy::basic("dev", "pw"))
        };
        let met = meet(&ask(port, Some(&basic)), |chain| {
            inspection(
                chain,
                "ghcr.io",
                std::slice::from_ref(&ca),
                &BTreeSet::new(),
            )
        });
        assert!(matches!(met, Met::Inspected(_)), "{met:?}");
        assert_eq!(read.get(), 1);
        let asked = asked.lock().unwrap();
        assert!(!asked[0].contains("Proxy-Authorization"));
        assert!(asked[1].contains("Proxy-Authorization: Basic ZGV2OnB3\r\n"));

        // No login here: the line names the command that sets one.
        let (port, _) = proxy(vec![wants_basic], None);
        let met = meet(&ask(port, None), |_| unreachable!());
        let (ok, line) = said("proxy:3128", &met);
        assert!(!ok && line.contains("`umpio proxy login`"), "{line}");

        // A login the proxy refuses says so.
        let (port, _) = proxy(vec![wants_basic, wants_basic], None);
        let met = meet(&ask(port, Some(&basic)), |_| unreachable!());
        let (_, line) = said("proxy:3128", &met);
        assert!(line.contains("refused the login"), "{line}");

        let ntlm = "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM\r\n\
                    Proxy-Authenticate: Negotiate\r\n\r\n";
        let (port, _) = proxy(vec![ntlm], None);
        let met = meet(&ask(port, Some(&basic)), |_| unreachable!());
        let (ok, line) = said("proxy:3128", &met);
        assert!(
            !ok && line.contains("px") && line.contains("company-proxy.md"),
            "{line}"
        );
        assert_eq!(read.get(), 2, "NTLM reads no password");
    }

    #[test]
    fn reading_the_password_takes_none_of_the_probes_time() {
        let ms = Duration::from_millis;
        let met = bounded(
            ms(200),
            |login| match login() {
                Ok(auth) if auth.as_str() == "Basic x" => Met::Public,
                other => Met::Unread(format!("{other:?}")),
            },
            || {
                std::thread::sleep(ms(600));
                Ok(Zeroizing::new("Basic x".into()))
            },
        );
        assert!(matches!(met, Met::Public), "{met:?}");
        let met = bounded(
            ms(100),
            move |_| {
                std::thread::sleep(ms(400));
                Met::Public
            },
            || unreachable!(),
        );
        assert!(matches!(met, Met::Unanswered(_)), "{met:?}");
    }

    #[test]
    fn a_refusal_of_the_target_passes_and_a_proxy_that_isnt_there_fails() {
        let (port, _) = proxy(vec!["HTTP/1.1 403 Forbidden\r\n\r\n"], None);
        let met = meet(&ask(port, None), |_| unreachable!());
        let (ok, line) = said("proxy:3128", &met);
        assert!(
            ok && line.contains("refused ghcr.io:443 (403 Forbidden)"),
            "{line}"
        );

        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let met = meet(&ask(port, None), |_| unreachable!());
        let (ok, line) = said("localhost:1", &met);
        assert!(!ok && line.contains("didn't answer"), "{line}");

        let (port, _) = proxy(vec!["SSH-2.0-OpenSSH_9.9\r\n\r\n"], None);
        let met = meet(&ask(port, None), |_| unreachable!());
        let (ok, line) = said("proxy:3128", &met);
        assert!(!ok && line.contains("not HTTP"), "{line}");

        // Opened, and nothing speaks TLS in it.
        let (port, _) = proxy(vec![OPENED], None);
        let met = meet(&ask(port, None), |_| unreachable!());
        assert!(matches!(met, Met::NoTls(_)), "{met:?}");
    }
}
