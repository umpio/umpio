//! Egress through a company proxy (`[proxy]` of config.toml or the organization baseline):
//! which targets the gate and the vault dial through it, and the CONNECT handshake both speak.
//! The decisions here are what `docs/design/proxy.md` settles; the gate dials, this decides.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::host::{self, host_matches, is_private};

/// The vault binding that holds the password of the proxy's Basic login.
pub const PROXY_BINDING: &str = "proxy";

/// The most of a proxy's answer to CONNECT read before its blank line.
pub const MAX_ANSWER: usize = 16 << 10;

/// The proxy every target goes through but those that go direct.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct UpstreamProxy {
    /// A name, an address, or [`crate::THIS_MACHINE`] for a helper on this machine.
    pub host: String,
    pub port: u16,
    /// Targets that go direct: host patterns as rules take them (`*.corp.example`), addresses
    /// and CIDRs, matched against the name and the addresses it resolves to here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_proxy: Vec<String>,
    /// Private targets (a rule with private access allows them) that go through the proxy
    /// instead of direct, in `no_proxy`'s form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_via_proxy: Vec<String>,
    /// CONNECT to the address the gate vetted, never the name: a name must resolve here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_address: bool,
    /// The user of a Basic login, whose password is the [`PROXY_BINDING`] binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// How one dial goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// To the target's vetted addresses, as without a proxy.
    Direct,
    /// CONNECT (or an absolute-form request) naming the target.
    ByName,
    /// CONNECT naming each vetted address in turn.
    ByAddress,
}

/// What a lookup here found of a target.
#[derive(Clone, Copy, Debug)]
pub enum Lookup<'a> {
    /// Its addresses, vetted for the request's reach.
    Found(&'a [IpAddr]),
    /// No answer: the resolver here knows only internal names, or none.
    None,
}

/// Why a target can't be dialed through the proxy at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unroutable(pub String);

impl UpstreamProxy {
    /// `host:port`, an IPv6 address bracketed.
    pub fn authority(&self) -> String {
        authority(&self.host, self.port)
    }

    /// Whether `no_proxy` sends `host` direct by its name alone, before any lookup.
    pub fn direct_by_name(&self, host: &str) -> bool {
        names(&self.no_proxy, host, &[])
    }

    /// How a dial to `host` goes, once a lookup here (`found`) and the vetting of its
    /// addresses passed. `host` is canonical. What `no_proxy` names, by name or by an address,
    /// goes direct, whatever else names it. Otherwise a private address in the answer makes it
    /// a private target, which goes direct unless `private_via_proxy` names it, and any other
    /// goes through the proxy. A name that doesn't resolve here goes by name, which the proxy
    /// resolves, unless `by_address`.
    pub fn route(&self, host: &str, found: Lookup<'_>) -> Result<Route, Unroutable> {
        let via = if self.by_address {
            Route::ByAddress
        } else {
            Route::ByName
        };
        if self.direct_by_name(host) {
            return Ok(Route::Direct);
        }
        let addrs = match found {
            Lookup::Found(addrs) => addrs,
            Lookup::None if self.by_address => {
                return Err(Unroutable(format!(
                    "{host} doesn't resolve here, and the proxy is dialed by address \
                     (`by_address`), so the gate can't vet where it leads"
                )));
            }
            Lookup::None => return Ok(Route::ByName),
        };
        if names(&self.no_proxy, host, addrs) {
            return Ok(Route::Direct);
        }
        if addrs.iter().any(|a| is_private(*a)) && !names(&self.private_via_proxy, host, addrs) {
            return Ok(Route::Direct);
        }
        Ok(via)
    }

    /// Of `addrs`, those a target that goes [`Route::Direct`] dials: all of them when
    /// `no_proxy` names the host, otherwise those `no_proxy` names and the private ones that
    /// `private_via_proxy` doesn't. A public address beside them in the answer never goes
    /// direct, so a name someone else's DNS answers can't send the gate around the proxy.
    pub fn direct_addrs(&self, host: &str, addrs: &[IpAddr]) -> Vec<IpAddr> {
        if self.direct_by_name(host) {
            return addrs.to_vec();
        }
        let via_proxy = names(&self.private_via_proxy, host, &[]);
        addrs
            .iter()
            .copied()
            .filter(|a| {
                covers(&self.no_proxy, *a)
                    || (is_private(*a) && !via_proxy && !covers(&self.private_via_proxy, *a))
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "proxy_props.rs"]
mod props;

/// Whether one of `patterns` covers `host` or one of its addresses.
fn names(patterns: &[String], host: &str, addrs: &[IpAddr]) -> bool {
    patterns
        .iter()
        .any(|p| host_matches(p, host) || addrs.iter().any(|a| host_matches(p, &a.to_string())))
}

/// Whether one of `patterns` covers the address `a`.
fn covers(patterns: &[String], a: IpAddr) -> bool {
    let a = a.to_string();
    patterns.iter().any(|p| host_matches(p, &a))
}

/// `host:port`, an IPv6 address bracketed.
pub fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The host and port of a proxy URL (`http://proxy.corp.example:8080`), the host canonical:
/// this machine's loopback names become [`crate::THIS_MACHINE`], where the gate reaches a
/// helper running here.
pub fn parse_url(url: &str) -> Result<(String, u16), String> {
    let url = url.trim();
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("`{url}` is no URL: give it as http://<host>:<port>"))?;
    match scheme.to_ascii_lowercase().as_str() {
        "http" => {}
        "https" | "socks" | "socks4" | "socks5" | "socks5h" => {
            return Err(format!(
                "a proxy is spoken to over http:// only, not {scheme}://; most offer it too"
            ));
        }
        _ => {
            return Err(format!(
                "`{scheme}://` is no proxy scheme: give http://<host>:<port>"
            ));
        }
    }
    let (auth, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if !matches!(path, "" | "/") {
        return Err(format!("a proxy URL has no path (`{path}`)"));
    }
    if auth.contains('@') {
        return Err(
            "a login goes in `login`, its password as a secret ref, never in the URL".into(),
        );
    }
    let (host, port) = host::split_authority(auth).map_err(|e| format!("`{auth}`: {e}"))?;
    let port = port.ok_or_else(|| format!("give the proxy's port: http://{auth}:<port>"))?;
    let host = match host.parse::<IpAddr>() {
        Ok(ip) if ip.is_loopback() => crate::THIS_MACHINE.to_string(),
        _ if host == "localhost" || host.ends_with(".localhost") => crate::THIS_MACHINE.into(),
        _ => host,
    };
    Ok((host, port))
}

/// A `no_proxy` or `private_via_proxy` entry in the form [`host_matches`] compares, or why it
/// isn't one. The forms proxy variables use for "this domain and below" (`.corp.example`)
/// are refused with the two entries that say it here.
pub fn parse_pattern(entry: &str) -> Result<String, String> {
    let e = entry.trim();
    if let Some(domain) = e.strip_prefix('.') {
        return Err(format!(
            "`{e}`: write `{domain}` and `*.{domain}`, the name and the names under it"
        ));
    }
    if e.contains(':') && !e.contains('/') && e.parse::<IpAddr>().is_err() {
        return Err(format!(
            "`{e}`: an entry covers every port; leave the port out"
        ));
    }
    host::normalize_pattern(e).ok_or_else(|| format!("`{e}` is no host, address or CIDR"))
}

/// The CONNECT request for `target` (`host:port`), with `auth` as its `Proxy-Authorization`.
pub fn connect_request(target: &str, auth: Option<&str>) -> Zeroizing<Vec<u8>> {
    let auth_len = auth.map_or(0, |a| a.len() + 23);
    let mut out = Zeroizing::new(Vec::with_capacity(48 + 2 * target.len() + auth_len));
    out.extend_from_slice(b"CONNECT ");
    out.extend_from_slice(target.as_bytes());
    out.extend_from_slice(b" HTTP/1.1\r\nHost: ");
    out.extend_from_slice(target.as_bytes());
    out.extend_from_slice(b"\r\n");
    if let Some(a) = auth {
        out.extend_from_slice(b"Proxy-Authorization: ");
        out.extend_from_slice(a.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// `Proxy-Authorization` for a Basic login.
pub fn basic(username: &str, password: &str) -> Zeroizing<String> {
    use base64::Engine;
    let pair = Zeroizing::new(format!("{username}:{password}"));
    Zeroizing::new(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(pair.as_bytes())
    ))
}

/// Why the proxy didn't open a tunnel, or didn't forward a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyError {
    /// 407: it wants a login, in these schemes (`Basic`, `NTLM`, `Negotiate`); `sent`: the
    /// gate sent one, which it refused.
    Login { schemes: Vec<String>, sent: bool },
    /// 403 and other refusals of the company's policy.
    Refused { status: u16, reason: String },
    /// It couldn't reach the target (502, 503, 504).
    Unreachable { status: u16, reason: String },
    /// No answer, a broken one, or a closed connection.
    Broken(String),
}

impl ProxyError {
    /// The line a refused request's answer and event carry.
    pub fn message(&self, proxy: &str, target: &str) -> String {
        match self {
            ProxyError::Login { schemes, sent } => {
                let basic = schemes.iter().any(|s| s.eq_ignore_ascii_case("basic"));
                let said = if schemes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", schemes.join(", "))
                };
                if !basic && !schemes.is_empty() {
                    format!(
                        "the company proxy {proxy} wants a login umpio doesn't speak{said}; a \
                         helper on this machine that speaks it, such as px, can be the proxy"
                    )
                } else if *sent {
                    format!(
                        "the company proxy {proxy} refused the login; `umpio proxy login` sets \
                         it again"
                    )
                } else {
                    format!(
                        "the company proxy {proxy} wants a login{said}; `umpio proxy login` \
                         sets it"
                    )
                }
            }
            ProxyError::Refused { status, reason } => {
                format!("the company proxy {proxy} refused {target} ({status} {reason})")
            }
            ProxyError::Unreachable { status, reason } => {
                format!("the company proxy {proxy} couldn't reach {target} ({status} {reason})")
            }
            ProxyError::Broken(why) => format!("the company proxy {proxy}: {why}"),
        }
    }

    /// What the answer `status` with `reason` and these `Proxy-Authenticate` schemes means;
    /// `None` for a 2xx, which opened the tunnel.
    pub fn of(status: u16, reason: &str, schemes: Vec<String>, sent: bool) -> Option<Self> {
        let reason = reason.chars().take(120).collect::<String>();
        match status {
            200..=299 => None,
            407 => Some(ProxyError::Login { schemes, sent }),
            502..=504 => Some(ProxyError::Unreachable { status, reason }),
            _ => Some(ProxyError::Refused { status, reason }),
        }
    }
}

/// A proxy's answer head.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub reason: String,
    /// The schemes of its `Proxy-Authenticate` headers.
    pub schemes: Vec<String>,
    /// How many bytes the head took.
    pub len: usize,
}

/// The answer head at the start of `buf`; `Ok(None)` while it isn't whole.
pub fn parse_answer(buf: &[u8]) -> Result<Option<Answer>, String> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() >= MAX_ANSWER {
            return Err(format!("its answer's head passed {} KiB", MAX_ANSWER >> 10));
        }
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(format!("it answered `{}`, not HTTP", clip(status_line)));
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(|| format!("it answered `{}`", clip(status_line)))?;
    let reason = parts.next().unwrap_or_default().trim().to_string();
    let schemes = lines
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case("proxy-authenticate"))
        .filter_map(|(_, value)| value.split_whitespace().next())
        .map(|s| s.trim_end_matches(',').to_string())
        .collect();
    Ok(Some(Answer {
        status,
        reason,
        schemes,
        len: end + 4,
    }))
}

fn clip(s: &str) -> String {
    s.chars().take(80).collect()
}

/// Open a tunnel to `target` over `io`, a connection to the proxy: the bytes the proxy sent
/// after its answer, which belong to the tunnel.
#[cfg(feature = "dial")]
pub async fn handshake<S>(
    io: &mut S,
    target: &str,
    auth: Option<&str>,
    limit: std::time::Duration,
) -> Result<Vec<u8>, ProxyError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let exchange = async {
        io.write_all(&connect_request(target, auth))
            .await
            .map_err(|e| ProxyError::Broken(format!("sending CONNECT: {e}")))?;
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        loop {
            let n = io
                .read(&mut chunk)
                .await
                .map_err(|e| ProxyError::Broken(format!("reading its answer: {e}")))?;
            if n == 0 {
                return Err(ProxyError::Broken(
                    "it closed the connection without an answer".into(),
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(a) = parse_answer(&buf).map_err(ProxyError::Broken)? {
                return match ProxyError::of(a.status, &a.reason, a.schemes, auth.is_some()) {
                    None => Ok(buf.split_off(a.len)),
                    Some(e) => Err(e),
                };
            }
        }
    };
    tokio::time::timeout(limit, exchange).await.map_err(|_| {
        ProxyError::Broken(format!("no answer to CONNECT within {} s", limit.as_secs()))
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes the proxy sends after its answer are the tunnel's, however its answer is cut
    /// into reads; a refusal is the proxy's error, and silence ends at the limit.
    #[cfg(feature = "dial")]
    #[tokio::test(start_paused = true)]
    async fn a_tunnel_keeps_what_the_proxy_sent_after_its_answer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let limit = std::time::Duration::from_secs(10);
        let answer = |parts: &'static [&'static [u8]]| async move {
            let (mut gate, mut proxy) = tokio::io::duplex(4096);
            let said = tokio::spawn(async move {
                let mut asked = vec![0u8; 4096];
                let n = proxy.read(&mut asked).await.unwrap();
                for part in parts {
                    proxy.write_all(part).await.unwrap();
                    tokio::task::yield_now().await;
                }
                (String::from_utf8_lossy(&asked[..n]).into_owned(), proxy)
            });
            let got = handshake(&mut gate, "example.com:443", Some("Basic eA=="), limit).await;
            (got, said.await.unwrap())
        };
        let (got, (asked, _proxy)) = answer(&[b"HTTP/1.1 200 OK\r\n\r\n\x16\x03\x01"]).await;
        assert_eq!(got.unwrap(), b"\x16\x03\x01");
        assert!(
            asked.starts_with("CONNECT example.com:443 HTTP/1.1\r\n"),
            "{asked}"
        );
        assert!(
            asked.contains("Proxy-Authorization: Basic eA==\r\n"),
            "{asked}"
        );
        let (got, _) = answer(&[b"HTTP/1.1 200 Conn", b"ection established\r\n", b"\r\nhi"]).await;
        assert_eq!(got.unwrap(), b"hi");
        let (got, _) = answer(&[b"HTTP/1.1 200 OK\r\n\r\n"]).await;
        assert!(got.unwrap().is_empty());
        const REFUSED: &[u8] = b"HTTP/1.1 407 Login\r\nProxy-Authenticate: Basic realm=x\r\n\r\n";
        let (got, _) = answer(&[REFUSED]).await;
        assert!(
            matches!(got, Err(ProxyError::Login { sent: true, ref schemes }) if schemes == &["Basic"]),
            "{got:?}"
        );
        let (got, _) = answer(&[]).await;
        assert!(
            matches!(&got, Err(ProxyError::Broken(why)) if why.contains("within 10 s")),
            "{got:?}"
        );
    }

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    fn proxy() -> UpstreamProxy {
        UpstreamProxy {
            host: "proxy.corp.example".into(),
            port: 8080,
            no_proxy: vec!["*.corp.example".into(), "203.0.113.0/24".into()],
            private_via_proxy: vec!["*.dmz.example".into()],
            by_address: false,
            username: None,
        }
    }

    #[test]
    fn a_proxy_url_is_http_with_a_port_and_no_login() {
        assert_eq!(
            parse_url("http://Proxy.Corp.Example:8080/").unwrap(),
            ("proxy.corp.example".into(), 8080)
        );
        assert_eq!(
            parse_url("HTTP://10.0.0.1:3128").unwrap(),
            ("10.0.0.1".into(), 3128)
        );
        assert_eq!(
            parse_url("http://[fd00::1]:3128").unwrap(),
            ("fd00::1".into(), 3128)
        );
        for here in [
            "http://localhost:3128",
            "http://127.0.0.1:3128",
            "http://[::1]:3128",
        ] {
            assert_eq!(
                parse_url(here).unwrap(),
                (crate::THIS_MACHINE.into(), 3128),
                "{here}"
            );
        }
        let err = |u: &str| parse_url(u).unwrap_err();
        assert!(err("http://proxy:").contains("proxy"));
        assert!(err("http://proxy.corp.example").contains("port"));
        assert!(err("http://me:secret@proxy:8080").contains("secret ref"));
        assert!(!err("http://me:secret@proxy:8080").contains("secret@"));
        assert!(err("https://proxy:8443").contains("http:// only"));
        assert!(err("socks5://proxy:1080").contains("http:// only"));
        assert!(err("http://proxy:8080/wpad.dat").contains("no path"));
        assert!(err("proxy:8080").contains("http://"));
    }

    #[test]
    fn entries_take_the_rules_forms_and_name_the_env_variables_form() {
        assert_eq!(parse_pattern("Corp.Example").unwrap(), "corp.example");
        assert_eq!(parse_pattern("*.corp.example").unwrap(), "*.corp.example");
        assert_eq!(parse_pattern("10.0.0.0/8").unwrap(), "10.0.0.0/8");
        assert_eq!(parse_pattern("10.1.2.3").unwrap(), "10.1.2.3");
        assert_eq!(parse_pattern("fd00::1").unwrap(), "fd00::1");
        let dot = parse_pattern(".corp.example").unwrap_err();
        assert!(dot.contains("`corp.example` and `*.corp.example`"), "{dot}");
        assert!(
            parse_pattern("git.corp.example:22")
                .unwrap_err()
                .contains("port")
        );
        assert!(parse_pattern("not a host").is_err());
    }

    #[test]
    fn public_targets_go_through_the_proxy_and_private_ones_direct() {
        let p = proxy();
        let public = ips(&["93.184.216.34"]);
        assert_eq!(
            p.route("example.com", Lookup::Found(&public)),
            Ok(Route::ByName)
        );
        let private = ips(&["10.1.2.3"]);
        assert_eq!(
            p.route("wiki.intra.example", Lookup::Found(&private)),
            Ok(Route::Direct)
        );
        // A mixed answer is a private target: the rule allowed private addresses for it. Only
        // those go direct, never the public one beside them.
        let mixed = ips(&["93.184.216.34", "10.1.2.3"]);
        assert_eq!(
            p.route("both.example", Lookup::Found(&mixed)),
            Ok(Route::Direct)
        );
        assert_eq!(p.direct_addrs("both.example", &mixed), ips(&["10.1.2.3"]));
        // So with `no_proxy` naming a network: only the addresses in it.
        let mut p = proxy();
        p.no_proxy = vec!["203.0.113.0/24".into()];
        let answer = ips(&["93.184.216.34", "203.0.113.9"]);
        assert_eq!(
            p.route("portal.example", Lookup::Found(&answer)),
            Ok(Route::Direct)
        );
        assert_eq!(
            p.direct_addrs("portal.example", &answer),
            ips(&["203.0.113.9"])
        );
        // Named by its name, the whole answer.
        p.no_proxy.push("portal.example".into());
        assert_eq!(p.direct_addrs("portal.example", &answer), answer);
    }

    #[test]
    fn no_proxy_and_private_via_proxy_turn_the_route() {
        let p = proxy();
        let public = ips(&["93.184.216.34"]);
        // By name, before any lookup; the apex isn't under `*.`.
        assert_eq!(p.route("git.corp.example", Lookup::None), Ok(Route::Direct));
        assert_eq!(p.route("corp.example", Lookup::None), Ok(Route::ByName));
        // By an address the name resolved to.
        let company = ips(&["203.0.113.9"]);
        assert_eq!(
            p.route("portal.example", Lookup::Found(&company)),
            Ok(Route::Direct)
        );
        assert_eq!(
            p.route("203.0.113.9", Lookup::Found(&company)),
            Ok(Route::Direct)
        );
        // A private target the company reaches only through the proxy.
        let private = ips(&["10.1.2.3"]);
        assert_eq!(
            p.route("app.dmz.example", Lookup::Found(&private)),
            Ok(Route::ByName)
        );
        // private_via_proxy never sends a public target direct.
        assert_eq!(
            p.route("app.dmz.example", Lookup::Found(&public)),
            Ok(Route::ByName)
        );
    }

    #[test]
    fn a_name_only_the_proxy_resolves_goes_by_name_unless_by_address() {
        let mut p = proxy();
        assert_eq!(p.route("example.com", Lookup::None), Ok(Route::ByName));
        p.by_address = true;
        let err = p.route("example.com", Lookup::None).unwrap_err();
        assert!(err.0.contains("by_address"), "{err:?}");
        let public = ips(&["93.184.216.34"]);
        assert_eq!(
            p.route("example.com", Lookup::Found(&public)),
            Ok(Route::ByAddress)
        );
        let private = ips(&["10.1.2.3"]);
        assert_eq!(
            p.route("x.dmz.example", Lookup::Found(&private)),
            Ok(Route::ByAddress)
        );
        assert_eq!(
            p.route("wiki.intra.example", Lookup::Found(&private)),
            Ok(Route::Direct)
        );
    }

    #[test]
    fn connect_names_the_target_and_carries_the_login_only_when_given() {
        let req = connect_request("example.com:443", None);
        assert_eq!(
            &req[..],
            b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n"
        );
        let auth = basic("me", "pw");
        let req = connect_request("[2001:db8::1]:443", Some(&auth));
        let text = String::from_utf8(req.to_vec()).unwrap();
        assert!(
            text.starts_with("CONNECT [2001:db8::1]:443 HTTP/1.1\r\n"),
            "{text}"
        );
        assert!(
            text.contains("\r\nProxy-Authorization: Basic bWU6cHc=\r\n\r\n"),
            "{text}"
        );
        assert_eq!(authority("2001:db8::1", 443), "[2001:db8::1]:443");
    }

    #[test]
    fn an_answer_is_read_to_its_blank_line_and_what_follows_is_the_tunnels() {
        assert_eq!(parse_answer(b"HTTP/1.1 200 Connection est").unwrap(), None);
        let buf = b"HTTP/1.1 200 Connection established\r\nVia: squid\r\n\r\nSSH-2.0-x";
        let a = parse_answer(buf).unwrap().unwrap();
        assert_eq!(
            (a.status, a.reason.as_str()),
            (200, "Connection established")
        );
        assert!(a.schemes.is_empty());
        assert_eq!(&buf[a.len..], b"SSH-2.0-x");
        let buf = b"HTTP/1.0 407 Proxy Authentication Required\r\n\
                    Proxy-Authenticate: NTLM\r\nproxy-authenticate: Basic realm=\"corp\"\r\n\r\n";
        let a = parse_answer(buf).unwrap().unwrap();
        assert_eq!(
            (a.status, a.schemes),
            (407, vec!["NTLM".to_string(), "Basic".to_string()])
        );
        assert!(
            parse_answer(b"SSH-2.0-OpenSSH\r\n\r\n")
                .unwrap_err()
                .contains("not HTTP")
        );
        assert!(parse_answer(&[b'a'; MAX_ANSWER]).is_err());
    }

    #[test]
    fn a_refusal_says_whose_it_was_and_what_helps() {
        let login = |schemes: &[&str], sent| {
            let schemes = schemes.iter().map(|s| s.to_string()).collect();
            ProxyError::of(407, "Proxy Authentication Required", schemes, sent)
                .unwrap()
                .message("proxy.corp.example:8080", "example.com:443")
        };
        assert!(login(&["Basic"], false).contains("`umpio proxy login` sets it"));
        assert!(login(&["Basic"], true).contains("refused the login"));
        let ntlm = login(&["NTLM", "Negotiate"], false);
        assert!(
            ntlm.contains("doesn't speak (NTLM, Negotiate)") && ntlm.contains("px"),
            "{ntlm}"
        );
        let refused = ProxyError::of(403, "Forbidden", vec![], false).unwrap();
        assert_eq!(
            refused.message("proxy:8080", "example.com:22"),
            "the company proxy proxy:8080 refused example.com:22 (403 Forbidden)"
        );
        assert!(matches!(
            ProxyError::of(503, "Service Unavailable", vec![], false),
            Some(ProxyError::Unreachable { status: 503, .. })
        ));
        assert_eq!(ProxyError::of(200, "OK", vec![], false), None);
    }
}
