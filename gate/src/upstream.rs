//! Dialing upstreams: resolve only after policy allowed the request, vet every address,
//! connect to exactly the vetted address, verify TLS for the policy host.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use hyper::client::conn::http1::{self, SendRequest};
use hyper::client::conn::http2;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use rustls_pki_types::ServerName;
use shared::creds::CredentialError;
use shared::events::Via;
use shared::host::{is_never_dialed, is_private, leaves_host};
use shared::policy::DenyReason;
use shared::proxy::{Lookup, PROXY_BINDING, Route, UpstreamProxy, authority};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use zeroize::Zeroizing;

use crate::body::Body;
use crate::state::State;
use shared::host::default_gateway;
use shared::hostdial::{HostDialError, OWN_ADDRESS};
use shared::resolve;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

#[derive(Debug)]
pub enum DialError {
    Denied(DenyReason),
    Failed(String),
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A local test server of the integration tests (`test-hooks` builds only): dialed at its
/// mapped address without the private-address check, and given credentials over plain HTTP.
/// Release builds have none.
pub fn test_server(state: &State, host: &str) -> Option<SocketAddr> {
    #[cfg(feature = "test-hooks")]
    return state
        .cfg
        .test_resolve
        .iter()
        .find(|(h, _)| h == host)
        .map(|(_, addr)| *addr);
    #[cfg(not(feature = "test-hooks"))]
    {
        let _ = (state, host);
        None
    }
}

/// Which addresses a dial may reach: private ones (`private`, a rule that allows them), and
/// only private ones (`private_only`, a credential going over plain HTTP).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reach {
    pub private: bool,
    pub private_only: bool,
}

impl Reach {
    /// Whether a connection dialed under `self` may carry a request that needs `want`: one
    /// that may reach private addresses carries only requests that may too, and one that may
    /// reach public ones carries none that must stay private.
    pub fn serves(self, want: Reach) -> bool {
        (want.private || !self.private) && (!want.private_only || self.private_only)
    }
}

/// How a dial left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Went {
    /// To the target's vetted addresses.
    Direct,
    /// Through a tunnel the company proxy opened (CONNECT).
    Tunnel,
    /// To the company proxy itself, which takes each plain HTTP/1.1 request in absolute form
    /// naming `authority`.
    Forward { authority: String },
}

impl Went {
    pub fn via(&self) -> Via {
        match self {
            Went::Direct => Via::Direct,
            Went::Tunnel | Went::Forward { .. } => Via::Proxy,
        }
    }

    /// What an event says of it: nothing without a company proxy.
    pub fn said(&self, state: &State) -> Option<Via> {
        state.policy().upstream_proxy.is_some().then(|| self.via())
    }
}

/// How long a name is looked up here before a dial through the company proxy goes by name: a
/// resolver that knows only internal names may answer no other at all.
const LOOKUP_BESIDE_PROXY: Duration = Duration::from_secs(3);
/// How long a name that didn't resolve here goes by name without being asked again.
const MISS_KEPT: Duration = Duration::from_secs(60);
const MISSES: usize = 1024;

/// Names that didn't resolve here lately, beside a company proxy: a resolver that never
/// answers costs one wait a minute, not one a request.
#[derive(Default)]
pub struct Misses(std::sync::Mutex<HashMap<String, Instant>>);

impl Misses {
    fn fresh(&self, host: &str) -> bool {
        crate::state::lock(&self.0)
            .get(host)
            .is_some_and(|at| at.elapsed() < MISS_KEPT)
    }

    fn note(&self, host: &str) {
        let mut m = crate::state::lock(&self.0);
        if m.len() >= MISSES {
            m.retain(|_, at| at.elapsed() < MISS_KEPT);
            if m.len() >= MISSES {
                m.clear();
            }
        }
        m.insert(host.to_string(), Instant::now());
    }
}

pub async fn dial_tcp(
    state: &State,
    host: &str,
    port: u16,
    allow_private: bool,
) -> Result<(Box<dyn Io>, Went), DialError> {
    let reach = Reach {
        private: allow_private,
        private_only: false,
    };
    dial_tcp_to(state, host, port, reach, false).await
}

/// A connection to `host:port` for a request under `reach`: direct, or through the company
/// proxy the policy names, in a tunnel unless `forward` (a plain HTTP/1.1 request, which goes
/// to the proxy itself). With `private_only` every address `host` resolves to must be private:
/// a credential that goes over plain HTTP goes to this machine (a model server's host), never
/// where a DNS answer points it, and never through the proxy.
pub async fn dial_tcp_to(
    state: &State,
    host: &str,
    port: u16,
    reach: Reach,
    forward: bool,
) -> Result<(Box<dyn Io>, Went), DialError> {
    let this_name = host.eq_ignore_ascii_case(shared::THIS_MACHINE);
    let policy = state.policy();
    let proxy = policy
        .upstream_proxy
        .as_ref()
        .filter(|p| !this_name && !reach.private_only && !p.direct_by_name(host));
    let Some(proxy) = proxy else {
        let addrs = direct_addrs(state, host, port, reach).await?;
        return Ok((
            connect(state, host, port, addrs, reach).await?,
            Went::Direct,
        ));
    };
    // Vetted here where the resolver answers, so a name that leads inward is refused before
    // the proxy sees it; one it doesn't answer, the proxy resolves.
    let vetted = match found_beside_proxy(state, host, port).await {
        Some((addrs, true)) => Some(addrs),
        Some((addrs, false)) => Some(vet(host, addrs, false, reach, || {
            this_machine_addrs(state)
        })?),
        None => None,
    };
    let ips: Vec<IpAddr> = vetted.iter().flatten().map(SocketAddr::ip).collect();
    let found = match vetted {
        Some(_) => Lookup::Found(&ips),
        None => Lookup::None,
    };
    match proxy
        .route(host, found)
        .map_err(|u| DialError::Failed(u.0))?
    {
        Route::Direct => {
            // Only the addresses that earned it: never a public one beside a private one.
            let direct = proxy.direct_addrs(host, &ips);
            let mut addrs = vetted.unwrap_or_default();
            addrs.retain(|a| direct.contains(&a.ip()));
            Ok((
                connect(state, host, port, addrs, reach).await?,
                Went::Direct,
            ))
        }
        Route::ByName => through(state, proxy, &authority(host, port), forward).await,
        Route::ByAddress => {
            let mut addrs = vetted.unwrap_or_default();
            addrs.sort_by_key(|a| a.is_ipv6());
            let mut last = DialError::Failed(format!("{host} has no addresses"));
            for addr in addrs {
                match through(state, proxy, &addr.to_string(), forward).await {
                    Ok(done) => return Ok(done),
                    Err(e @ DialError::Denied(_)) => return Err(e),
                    Err(e) => last = e,
                }
            }
            Err(last)
        }
    }
}

/// What a lookup here found of `host`, beside a proxy, and whether it is a test server, which
/// isn't vetted; `None` where the resolver didn't answer, now or within [`MISS_KEPT`].
async fn found_beside_proxy(
    state: &State,
    host: &str,
    port: u16,
) -> Option<(Vec<SocketAddr>, bool)> {
    if let Some(addr) = test_server(state, host) {
        return Some((vec![addr], true));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some((vec![SocketAddr::new(ip, port)], false));
    }
    if state.misses.fresh(host) {
        return None;
    }
    match resolve::lookup(host, port, LOOKUP_BESIDE_PROXY).await {
        Ok(addrs) if !addrs.is_empty() => Some((addrs, false)),
        _ => {
            state.misses.note(host);
            None
        }
    }
}

/// A connection through the company proxy to `target` (`host:port`): a tunnel it opened, or
/// with `forward` the connection to the proxy, for requests in absolute form.
async fn through(
    state: &State,
    proxy: &UpstreamProxy,
    target: &str,
    forward: bool,
) -> Result<(Box<dyn Io>, Went), DialError> {
    let mut io = dial_proxy(state, proxy).await?;
    if forward {
        let authority = target.to_string();
        return Ok((io, Went::Forward { authority }));
    }
    let login = proxy_login(state, proxy).await?;
    let auth = login.as_ref().map(|l| l.as_str());
    let rest = shared::proxy::handshake(&mut io, target, auth, CONNECT_TIMEOUT)
        .await
        .map_err(|e| DialError::Failed(e.message(&proxy.authority(), target)))?;
    let io: Box<dyn Io> = if rest.is_empty() {
        io
    } else {
        Box::new(crate::sniff::Rewind::new(rest, io))
    };
    Ok((io, Went::Tunnel))
}

/// A connection to the company proxy. It was the user's to name, so it may be private (on the
/// company's network, a helper on this machine); on Apple it leaves through the host, whose VPN
/// may be the only way to it.
async fn dial_proxy(state: &State, proxy: &UpstreamProxy) -> Result<Box<dyn Io>, DialError> {
    let reach = Reach {
        private: true,
        private_only: false,
    };
    let said = |e: DialError| {
        let why = match e {
            DialError::Denied(reason) => reason.message(&proxy.host),
            DialError::Failed(why) => why,
        };
        DialError::Failed(format!("the company proxy {}: {why}", proxy.authority()))
    };
    let addrs = direct_addrs(state, &proxy.host, proxy.port, reach)
        .await
        .map_err(said)?;
    connect(state, &proxy.host, proxy.port, addrs, reach)
        .await
        .map_err(said)
}

/// `Proxy-Authorization` for the company proxy, where it has a login: its password from the
/// vault.
pub async fn proxy_login(
    state: &State,
    proxy: &UpstreamProxy,
) -> Result<Option<Zeroizing<String>>, DialError> {
    let Some(user) = &proxy.username else {
        return Ok(None);
    };
    let Some(vault) = state.vault() else {
        return Err(DialError::Denied(DenyReason::Locked));
    };
    match vault.get(PROXY_BINDING).await {
        Ok(password) => Ok(Some(shared::proxy::basic(user, &password))),
        Err(CredentialError::Locked) => Err(DialError::Denied(DenyReason::Locked)),
        Err(CredentialError::NotBound) => Err(DialError::Failed(format!(
            "the company proxy's login is not registered with the vault; run `umpio up -e {}` \
             on the host",
            state.cfg.env
        ))),
        Err(CredentialError::Failed(m)) => {
            Err(DialError::Failed(format!("vault unavailable: {m}")))
        }
    }
}

/// The addresses a direct dial to `host` may go to: a test server's, an address named as the
/// host, this machine's from the host gateway, or what the resolver answers, vetted for
/// `reach`.
async fn direct_addrs(
    state: &State,
    host: &str,
    port: u16,
    reach: Reach,
) -> Result<Vec<SocketAddr>, DialError> {
    if let Some(addr) = test_server(state, host) {
        return Ok(vec![addr]);
    }
    let mut gateway = false;
    let addrs: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else if let Some(at) = state.cfg.host_gateway.as_deref()
        && host.eq_ignore_ascii_case(shared::THIS_MACHINE)
    {
        // Never DNS: on a LAN, a resolver may name another machine this.
        gateway = true;
        vec![SocketAddr::new(this_machine(at)?, port)]
    } else {
        resolve::lookup(host, port, CONNECT_TIMEOUT)
            .await
            .map_err(|e| DialError::Failed(e.message(host)))?
    };
    vet(host, addrs, gateway, reach, || this_machine_addrs(state))
}

/// A connection to the first of `addrs` that takes one.
async fn connect(
    state: &State,
    host: &str,
    port: u16,
    mut addrs: Vec<SocketAddr>,
    reach: Reach,
) -> Result<Box<dyn Io>, DialError> {
    let this_name = host.eq_ignore_ascii_case(shared::THIS_MACHINE);
    let (allow_private, private_only) = (reach.private, reach.private_only);
    // IPv4 first: many networks (CI runners among them) have no IPv6 route, and each address
    // that can't connect costs a timeout.
    addrs.sort_by_key(|a| a.is_ipv6());
    // Apple: an address a rule with private access allows leaves through the host, whose VPN
    // routes the VM's NAT doesn't follow. Not a credential over plain HTTP: that goes to this
    // machine.
    let host_dial = state
        .host_dial
        .get()
        .filter(|_| allow_private && !private_only);
    // Every address and how it failed: why one family can't connect shows beside the other.
    let mut failed = Vec::new();
    let mut timed_out = Timeout::Plain;
    for addr in addrs {
        if let Some(hd) = host_dial
            && leaves_host(addr.ip())
        {
            match hd
                .dial(addr, CONNECT_TIMEOUT + Duration::from_secs(2))
                .await
            {
                Ok(link) => return Ok(Box::new(link)),
                // This Mac, which only its own name reaches.
                Err(HostDialError::Refused(why)) if why == OWN_ADDRESS && !this_name => {
                    return Err(on_this_machine(host));
                }
                // The host's own address or a runtime network: dialed from here, as before.
                Err(HostDialError::Refused(_)) => {}
                Err(HostDialError::NoLink) => {
                    return Err(DialError::Failed(format!(
                        "no link to this Mac for {addr}: umpio's background watcher isn't \
                         running; `umpio up -e {}` starts it",
                        state.cfg.env
                    )));
                }
                Err(HostDialError::Failed(why)) => {
                    if why == "connect timed out" {
                        timed_out = timed_out.max(Timeout::OnNetwork);
                    }
                    failed.push(format!("{addr} from this Mac: {why}"));
                    continue;
                }
            }
        }
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok(Box::new(s));
            }
            Ok(Err(e)) => failed.push(format!("{addr}: {e}")),
            Err(_) => {
                timed_out = timed_out.max(if is_private(addr.ip()) {
                    Timeout::OnNetwork
                } else if state.host_dial.get().is_some() && !allow_private {
                    Timeout::MaybeVpn
                } else {
                    Timeout::Plain
                });
                failed.push(format!("{addr}: connect timed out"));
            }
        }
    }
    Err(DialError::Failed(cannot_connect(
        host, port, &failed, timed_out,
    )))
}

/// The addresses `host` resolved to, if a dial under `reach` may go to every one of them.
/// `gateway`: they are the host gateway the CLI names, not a DNS answer. `machine`: the
/// addresses that are this machine, asked only when a private one may be dialed.
fn vet(
    host: &str,
    addrs: Vec<SocketAddr>,
    gateway: bool,
    reach: Reach,
    machine: impl FnOnce() -> Vec<IpAddr>,
) -> Result<Vec<SocketAddr>, DialError> {
    if addrs.is_empty() {
        return Err(DialError::Failed(format!("{host} has no addresses")));
    }
    // Any private record taints the name: mixed answers are a rebinding trick.
    if addrs
        .iter()
        .any(|a| refused(a.ip(), gateway, reach.private))
    {
        return Err(DialError::Denied(DenyReason::PrivateAddress));
    }
    if reach.private_only && addrs.iter().any(|a| !is_private(a.ip())) {
        return Err(DialError::Denied(DenyReason::Guard {
            reason: format!(
                "{host} gets credentials over plain HTTP only on this machine, and it \
                 resolves elsewhere"
            ),
        }));
    }
    // Only this name reaches this machine, however it resolves (the host gateway, the runtime's
    // hosts file); another the sandbox's DNS answers for may point at it too, which no rule for
    // that name lets through.
    if !host.eq_ignore_ascii_case(shared::THIS_MACHINE) && reach.private {
        let machine = machine();
        if addrs.iter().any(|a| machine.contains(&a.ip())) {
            return Err(on_this_machine(host));
        }
    }
    Ok(addrs)
}

/// A name other than [`shared::THIS_MACHINE`] that resolved to this machine.
fn on_this_machine(host: &str) -> DialError {
    DialError::Denied(DenyReason::Guard {
        reason: format!(
            "{host} resolves to this machine, which a rule reaches only as `{}`",
            shared::THIS_MACHINE
        ),
    })
}

/// The addresses that are this machine, from the gate: the host gateway the CLI names
/// (`UMPIO_HOST_GATEWAY`), the one the runtime writes in the hosts file, and the default
/// gateway, which is the runtime's host.
fn this_machine_addrs(state: &State) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    if let Some(at) = state.cfg.host_gateway.as_deref()
        && let Ok(ip) = this_machine(at)
    {
        out.push(ip);
    }
    if let Ok(table) = std::fs::read_to_string("/proc/net/route")
        && let Some(gw) = default_gateway(&table)
    {
        out.push(gw);
    }
    if let Ok(hosts) = std::fs::read_to_string("/etc/hosts") {
        out.extend(gateway_in_hosts(&hosts));
    }
    out
}

/// The addresses a hosts file gives the runtime's names for its host.
fn gateway_in_hosts(hosts: &str) -> Vec<IpAddr> {
    hosts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('#').next()?.split_whitespace();
            let ip = fields.next()?.parse::<IpAddr>().ok()?;
            fields
                .any(|n| {
                    n.eq_ignore_ascii_case(shared::THIS_MACHINE)
                        || n.eq_ignore_ascii_case("host.containers.internal")
                })
                .then_some(ip)
        })
        .collect()
}

/// Whether `ip` is refused before a dial. The gateway is this machine, even in 10.212.0.0/16,
/// umpio's own never-dialed range that Apple's NAT networks take.
fn refused(ip: IpAddr, gateway: bool, allow_private: bool) -> bool {
    let nat = matches!(ip, IpAddr::V4(v4) if v4.octets()[..2] == [10, 212]);
    (is_never_dialed(ip) && !(gateway && nat)) || (!allow_private && is_private(ip))
}

/// [`shared::THIS_MACHINE`]'s address from `UMPIO_HOST_GATEWAY`: an address, or `route`,
/// the gate's default gateway.
fn this_machine(at: &str) -> Result<IpAddr, DialError> {
    shared::host::this_machine(at)
        .map_err(|why| DialError::Failed(format!("this machine's address: {why}")))
}

/// What a connect that timed out may mean, by what the gate knows of the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Timeout {
    Plain,
    /// A public address dialed from Apple's VM, whose NAT never goes onto the Mac's VPN.
    MaybeVpn,
    /// On the user's network or VPN: a private address, or one this Mac dialed.
    OnNetwork,
}

/// Why `host:port` can't be reached: each address's failure, and for one that timed out on
/// the user's network or VPN, what usually causes that.
fn cannot_connect(host: &str, port: u16, failed: &[String], timed_out: Timeout) -> String {
    let mut msg = format!("could not connect to {host}:{port} ({})", failed.join("; "));
    msg.push_str(match timed_out {
        Timeout::Plain => "",
        Timeout::MaybeVpn => {
            "; if this machine reaches it over a VPN, the rule needs private access"
        }
        Timeout::OnNetwork => "; is the network or VPN that reaches it up on this machine?",
    });
    msg
}

/// A dialed upstream connection, whether it speaks HTTP/2, and how it left.
pub struct Dialed {
    pub io: Box<dyn Io>,
    pub h2: bool,
    pub went: Went,
}

/// Dial `host` for HTTP/2 where `h2` (the client speaks it), else HTTP/1.1. Over TLS, HTTP/2
/// is offered (ALPN) and the server may choose HTTP/1.1; over plain HTTP it is spoken with
/// prior knowledge (h2c), and a server that doesn't speak it fails the request. Through a
/// company proxy, plain HTTP/1.1 goes to the proxy in absolute form and the rest in a tunnel.
pub async fn dial(
    state: &State,
    host: &str,
    port: u16,
    tls: bool,
    reach: Reach,
    h2: bool,
) -> Result<Dialed, DialError> {
    let (tcp, went) = dial_tcp_to(state, host, port, reach, !tls && !h2).await?;
    if !tls {
        return Ok(Dialed { io: tcp, h2, went });
    }
    let name = ServerName::try_from(host.to_string())
        .map_err(|_| DialError::Failed(format!("invalid TLS name {host}")))?;
    let connector = TlsConnector::from(state.tls_for(host));
    let connect = if h2 {
        connector
            .with_alpn(vec![b"h2".to_vec(), b"http/1.1".to_vec()])
            .connect(name, tcp)
    } else {
        connector.connect(name, tcp)
    };
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .map_err(|_| DialError::Failed(format!("TLS handshake with {host} timed out")))?
        .map_err(|e| DialError::Failed(tls_failed(&state.cfg.env, host, &e, &went)))?;
    let h2 = stream.get_ref().1.alpn_protocol() == Some(b"h2");
    Ok(Dialed {
        io: Box::new(stream),
        h2,
        went,
    })
}

/// Why the handshake with `host` failed; for a certificate no CA the gate trusts signed, how
/// the user trusts the host's own, or through the company proxy, the proxy's.
fn tls_failed(env: &str, host: &str, e: &std::io::Error, went: &Went) -> String {
    let unknown_ca = e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|e| {
            matches!(
                e,
                rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)
            )
        });
    let mut msg = format!("TLS handshake with {host} failed: {e}");
    if unknown_ca && *went != Went::Direct {
        msg.push_str(
            "; the company proxy may inspect TLS, signing with a CA of its own, which `umpio \
             setup` trusts for every host (config.toml's `cas`)",
        );
    } else if unknown_ca {
        msg.push_str(&format!(
            "; if {host} has a CA of its own (an internal service), the user can trust it for \
             this host: umpio allow -e {env} {host} --ca <file>"
        ));
    }
    msg
}

pub async fn http1_sender(io: Box<dyn Io>) -> Result<SendRequest<Body>, DialError> {
    let (sender, conn) = http1::Builder::new()
        .preserve_header_case(true)
        .handshake(TokioIo::new(io))
        .await
        .map_err(|e| DialError::Failed(format!("HTTP handshake failed: {e}")))?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    Ok(sender)
}

pub async fn http2_sender(io: Box<dyn Io>) -> Result<http2::SendRequest<Body>, DialError> {
    let (sender, conn) = http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .initial_stream_window_size(UP_STREAM_WINDOW)
        .initial_connection_window_size(UP_CONN_WINDOW)
        .max_header_list_size(MAX_HEADER_LIST)
        // A connection the network dropped (a VPN switch, a NAT timeout) ends instead of
        // taking the client's next streams.
        .keep_alive_interval(Duration::from_secs(30))
        .keep_alive_timeout(Duration::from_secs(20))
        .handshake(TokioIo::new(io))
        .await
        .map_err(|e| DialError::Failed(format!("HTTP/2 handshake failed: {e}")))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender)
}

/// HTTP/2 flow control for the sandbox's clients: how far one may send to the gate ahead of
/// its reading, on one stream and on the whole connection.
pub const STREAM_WINDOW: u32 = 256 << 10;
pub const CONN_WINDOW: u32 = 1 << 20;
/// The same for an upstream, whose responses come from far: a window is the most a stream
/// moves in a round trip, about 21 MB/s at 100 ms.
const UP_STREAM_WINDOW: u32 = 2 << 20;
/// The most of the responses its clients leave unread that one upstream connection holds.
const UP_CONN_WINDOW: u32 = 8 << 20;
// Over 20 MB/s a stream at 100 ms, and a stream its client stopped reading leaves room for
// the connection's others.
const _: () = assert!(UP_STREAM_WINDOW as u64 * 10 > 20_000_000);
const _: () = assert!(UP_CONN_WINDOW >= 4 * UP_STREAM_WINDOW);
/// What the gate buffers of a response for a client not reading it yet, per stream: with
/// `MAX_STREAMS` of them, the most one client connection holds.
pub const SEND_BUF: usize = 64 << 10;
/// The largest header block the gate takes over HTTP/2, decoded.
pub const MAX_HEADER_LIST: u32 = 64 << 10;

#[cfg(test)]
mod this_machine_tests {
    use super::{default_gateway, refused, this_machine};

    #[test]
    fn a_name_that_didnt_resolve_waits_a_minute_and_the_list_stays_bounded() {
        use super::{Duration, Instant, MISS_KEPT, MISSES, Misses};
        let m = Misses::default();
        m.note("intranet-only.example");
        assert!(m.fresh("intranet-only.example"));
        assert!(!m.fresh("other.example"));
        let stale = Instant::now() - MISS_KEPT - Duration::from_secs(1);
        let fill = |at: Instant| {
            let mut map = crate::state::lock(&m.0);
            map.clear();
            map.extend((0..MISSES).map(|i| (format!("h{i}.example"), at)));
        };
        fill(stale);
        assert!(!m.fresh("h0.example"));
        m.note("new.example");
        assert_eq!(crate::state::lock(&m.0).len(), 1, "stale names go first");
        fill(Instant::now());
        m.note("new.example");
        assert_eq!(
            crate::state::lock(&m.0).len(),
            1,
            "a full list of fresh ones starts over"
        );
        assert!(m.fresh("new.example"));
    }

    #[test]
    fn only_this_machine_is_dialed_in_umpios_own_range() {
        let gw: std::net::IpAddr = "10.212.3.1".parse().unwrap();
        assert!(!refused(gw, true, true));
        assert!(refused(gw, false, true));
        assert!(refused("10.212.0.2".parse().unwrap(), false, true));
        assert!(refused(gw, true, false));
        assert!(refused("127.0.0.1".parse().unwrap(), true, true));
        assert!(refused("169.254.169.254".parse().unwrap(), true, true));
    }

    #[test]
    fn this_machine_is_the_default_gateway_or_the_address_given() {
        // Apple's VM network: default via 192.168.71.1.
        let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
                     eth0\t0047A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\n\
                     eth0\t00000000\t0147A8C0\t0003\t0\t0\t0\t00000000\n";
        assert_eq!(
            default_gateway(table),
            Some("192.168.71.1".parse().unwrap())
        );
        assert_eq!(default_gateway("Iface\tDestination\tGateway\n"), None);
        assert_eq!(
            this_machine("10.0.0.1").unwrap(),
            "10.0.0.1".parse::<std::net::IpAddr>().unwrap()
        );
        assert!(this_machine("dns").is_err());
    }

    #[test]
    fn the_hosts_file_names_this_machine_by_the_runtimes_names() {
        let hosts = "127.0.0.1 localhost\n\
                     192.168.127.254 host.containers.internal host.docker.internal # podman\n\
                     10.0.0.9 db.corp.example\n\
                     # 10.0.0.10 host.docker.internal\n\
                     172.17.0.1\tHost.Docker.Internal\n";
        assert_eq!(
            super::gateway_in_hosts(hosts),
            [
                "192.168.127.254".parse::<std::net::IpAddr>().unwrap(),
                "172.17.0.1".parse().unwrap()
            ]
        );
    }
}

#[cfg(test)]
mod connect_tests {
    use super::{Timeout, Went, cannot_connect, tls_failed};

    #[test]
    fn an_unknown_ca_names_how_the_user_trusts_the_hosts_own_or_the_proxys() {
        let failed_via = |e: rustls::Error, went: Went| {
            let e = std::io::Error::new(std::io::ErrorKind::InvalidData, e);
            tls_failed("web", "api.internal", &e, &went)
        };
        let failed = |e: rustls::Error| failed_via(e, Went::Direct);
        let proxied = failed_via(
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
            Went::Tunnel,
        );
        assert!(
            proxied.ends_with("trusts for every host (config.toml's `cas`)"),
            "{proxied}"
        );
        let unknown = failed(rustls::Error::InvalidCertificate(
            rustls::CertificateError::UnknownIssuer,
        ));
        assert!(
            unknown.ends_with("umpio allow -e web api.internal --ca <file>"),
            "{unknown}"
        );
        let expired = failed(rustls::Error::InvalidCertificate(
            rustls::CertificateError::Expired,
        ));
        assert!(!expired.contains("--ca"), "{expired}");
    }

    #[test]
    fn a_timeout_on_the_users_network_asks_about_it() {
        let failed = ["10.10.0.8:443: connect timed out".to_string()];
        assert_eq!(
            cannot_connect("kb.example", 443, &failed, Timeout::OnNetwork),
            "could not connect to kb.example:443 (10.10.0.8:443: connect timed out); is the \
             network or VPN that reaches it up on this machine?"
        );
        let failed = ["203.0.113.5:443: connect timed out".to_string()];
        assert_eq!(
            cannot_connect("api.example", 443, &failed, Timeout::Plain),
            "could not connect to api.example:443 (203.0.113.5:443: connect timed out)"
        );
        assert!(
            cannot_connect("api.example", 443, &failed, Timeout::MaybeVpn).ends_with(
                "; if this machine reaches it over a VPN, the rule needs private access"
            )
        );
    }
}

/// Whatever a name resolves to, a dial goes only where its reach allows, to every address:
/// never where the gate never dials (the host gateway, in its own range, aside), to no private
/// address without private access, only to private ones for a credential over plain HTTP, and
/// to this machine only by its own name. The cases come from a seeded generator.
#[cfg(test)]
mod vet_props {
    use std::net::{IpAddr, SocketAddr};

    use shared::host::{is_never_dialed, is_private};

    use super::{DialError, Reach, vet};
    use crate::screen::props::Rng;

    const ADDRS: &[&str] = &[
        // Public.
        "8.8.8.8",
        "93.184.216.34",
        "2606:4700::1111",
        // RFC 1918, CGNAT, unique-local.
        "10.0.0.5",
        "172.16.3.4",
        "192.168.1.20",
        "100.64.0.1",
        "fd12::1",
        // Loopback, metadata.
        "127.0.0.1",
        "::1",
        "169.254.169.254",
        "fd00:ec2::254",
        // umpio's own range, where Apple's NAT networks are.
        "10.212.0.2",
        "10.212.3.1",
        // A v4 address written as v6.
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.5",
        "::ffff:8.8.8.8",
        // NAT64: well-known (a public v4 inside), local-use.
        "64:ff9b::808:808",
        "64:ff9b:1::a00:5",
    ];

    /// The addresses that are this machine, as a runtime gives them: private.
    const MACHINE: &[&str] = &["10.0.0.5", "192.168.1.20", "10.212.3.1", "fd12::1"];

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn in_umpios_range(ip: IpAddr) -> bool {
        matches!(ip, IpAddr::V4(v4) if v4.octets()[..2] == [10, 212])
    }

    #[test]
    fn a_dial_goes_only_where_its_reach_allows() {
        let mut rng = Rng(0x7665_745f_6164_6472);
        let mut allowed = 0;
        for _ in 0..20_000 {
            let this_name = rng.below(2) == 0;
            let host = if this_name {
                shared::THIS_MACHINE
            } else {
                "api.example"
            };
            // The host gateway is one address, for this machine's own name only.
            let gateway = this_name && rng.below(2) == 0;
            let n = if gateway { 1 } else { 1 + rng.below(4) };
            let addrs: Vec<SocketAddr> = (0..n)
                .map(|_| SocketAddr::new(ip(rng.pick(ADDRS)), 443))
                .collect();
            let reach = Reach {
                private: rng.below(2) == 0,
                private_only: rng.below(3) == 0,
            };
            let machine: Vec<IpAddr> = MACHINE
                .iter()
                .filter(|_| rng.below(2) == 0)
                .map(|s| ip(s))
                .collect();
            let asked = std::cell::Cell::new(false);
            let vetted = vet(host, addrs.clone(), gateway, reach, || {
                asked.set(true);
                machine.clone()
            });

            let ips = || addrs.iter().map(SocketAddr::ip);
            let never = ips().any(|a| is_never_dialed(a) && !(gateway && in_umpios_range(a)));
            let private = !reach.private && ips().any(is_private);
            let elsewhere = reach.private_only && ips().any(|a| !is_private(a));
            let here = !this_name && reach.private && ips().any(|a| machine.contains(&a));
            let case = format!("{host} {addrs:?} gateway={gateway} {reach:?} {machine:?}");
            match vetted {
                Ok(v) => {
                    allowed += 1;
                    assert_eq!(v, addrs, "{case}");
                    assert!(!never && !private && !elsewhere && !here, "{case}");
                }
                Err(DialError::Denied(_)) => {
                    assert!(never || private || elsewhere || here, "refused: {case}");
                }
                Err(DialError::Failed(e)) => panic!("{case}: {e}"),
            }
            // This machine's addresses are read only for a name that isn't its own, with
            // private access.
            assert!(!asked.get() || (!this_name && reach.private), "{case}");
        }
        assert!(allowed > 1000, "only {allowed} cases were allowed");
    }
}

#[cfg(test)]
mod reach_tests {
    use super::Reach;

    #[test]
    fn a_kept_connection_carries_only_requests_its_dial_was_vetted_for() {
        let public = Reach::default();
        let private = Reach {
            private: true,
            private_only: false,
        };
        let here = Reach {
            private: true,
            private_only: true,
        };
        assert!(public.serves(public) && private.serves(private) && here.serves(here));
        // A model server rule dialed it; open egress or an approved request must not ride it.
        assert!(!private.serves(public) && !here.serves(public));
        // A token over plain HTTP needs a dial that found only private addresses.
        assert!(!public.serves(here) && !private.serves(here));
        assert!(here.serves(private));
    }
}
