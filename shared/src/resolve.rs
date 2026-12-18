//! Upstream names to addresses through the system's resolver, one address family at a time.
//! Asked for both, musl fails the whole name when either answer is SERVFAIL, and some
//! resolvers fail every AAAA query.

use std::ffi::{CStr, CString};
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::time::Duration;

use tokio::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub enum LookupError {
    TimedOut,
    /// The resolver answered that the name doesn't exist.
    NoName(String),
    /// The name has no address of the family asked.
    NoAddress(String),
    Failed(String),
}

impl LookupError {
    fn from_code(code: libc::c_int) -> Self {
        if code == libc::EAI_SYSTEM {
            return LookupError::Failed(std::io::Error::last_os_error().to_string());
        }
        // SAFETY: gai_strerror returns a static NUL-terminated string for any code.
        let said = unsafe { CStr::from_ptr(libc::gai_strerror(code)) }
            .to_string_lossy()
            .into_owned();
        match code {
            libc::EAI_NONAME => LookupError::NoName(said),
            libc::EAI_NODATA => LookupError::NoAddress(said),
            _ => LookupError::Failed(said),
        }
    }

    /// The line a 502 or the self-test shows for `host`.
    pub fn message(&self, host: &str) -> String {
        match self {
            LookupError::TimedOut => format!("DNS lookup for {host} timed out"),
            e => format!("DNS lookup for {host} failed: {e}"),
        }
    }
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LookupError::TimedOut => f.write_str("timed out"),
            LookupError::NoName(said)
            | LookupError::NoAddress(said)
            | LookupError::Failed(said) => f.write_str(said),
        }
    }
}

type Found = Result<Vec<SocketAddr>, LookupError>;

/// How long IPv6's answer is waited for once IPv4's came (RFC 8305's resolution delay): the
/// gate dials IPv6 only after IPv4 fails, and musl takes its whole timeout to give up on a
/// resolver that fails AAAA.
const RESOLUTION_DELAY: Duration = Duration::from_millis(50);

/// `host`'s addresses on `port`, IPv4 first, within `timeout`: one family's when the other
/// fails.
pub async fn lookup(host: &str, port: u16, timeout: Duration) -> Found {
    let deadline = Instant::now() + timeout;
    let v4 = ask(host, port, libc::AF_INET, deadline);
    let v6 = ask(host, port, libc::AF_INET6, deadline);
    ipv4_first(v4, v6).await
}

async fn ipv4_first(v4: impl Future<Output = Found>, v6: impl Future<Output = Found>) -> Found {
    let v4 = v4.await;
    let v6 = if v4.is_ok() {
        tokio::time::timeout(RESOLUTION_DELAY, v6)
            .await
            .unwrap_or(Err(LookupError::TimedOut))
    } else {
        v6.await
    };
    merge(v4, v6)
}

fn merge(v4: Found, v6: Found) -> Found {
    match (v4, v6) {
        (Ok(mut addrs), Ok(more)) => {
            addrs.extend(more);
            Ok(addrs)
        }
        (Ok(addrs), Err(_)) | (Err(_), Ok(addrs)) => Ok(addrs),
        // Only IPv6 could have answered: its failure is the cause.
        (Err(LookupError::NoAddress(_)), Err(e)) => Err(e),
        (Err(e), Err(_)) => Err(e),
    }
}

/// One family's lookup, asked now (not when first polled), answered by `deadline`.
fn ask(
    host: &str,
    port: u16,
    family: libc::c_int,
    deadline: Instant,
) -> impl Future<Output = Found> + use<> {
    let asked = CString::new(host)
        .map(|name| tokio::task::spawn_blocking(move || getaddrinfo(&name, port, family)));
    async move {
        let Ok(asked) = asked else {
            return Err(LookupError::Failed("a NUL in the name".into()));
        };
        match tokio::time::timeout_at(deadline, asked).await {
            Err(_) => Err(LookupError::TimedOut),
            Ok(Err(e)) => Err(LookupError::Failed(e.to_string())),
            Ok(Ok(found)) => found,
        }
    }
}

fn getaddrinfo(
    name: &CStr,
    port: u16,
    family: libc::c_int,
) -> Result<Vec<SocketAddr>, LookupError> {
    // SAFETY: an addrinfo of zeros is valid: integers and null pointers.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = family;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated, `hints` and `list` live in this frame, and a list
    // returned is freed below, once.
    let code = unsafe { libc::getaddrinfo(name.as_ptr(), std::ptr::null(), &hints, &mut list) };
    if code != 0 {
        return Err(LookupError::from_code(code));
    }
    let mut addrs = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is a node of the list getaddrinfo returned, not yet freed.
        let node = unsafe { &*at };
        if let Some(addr) = socket_addr(node, port) {
            addrs.push(addr);
        }
        at = node.ai_next;
    }
    // SAFETY: `list` came from a getaddrinfo that succeeded, and nothing reads it after.
    unsafe { libc::freeaddrinfo(list) };
    Ok(addrs)
}

fn socket_addr(node: &libc::addrinfo, port: u16) -> Option<SocketAddr> {
    let len = usize::try_from(node.ai_addrlen).unwrap_or(0);
    if node.ai_addr.is_null() {
        return None;
    }
    match node.ai_family {
        libc::AF_INET if len >= size_of::<libc::sockaddr_in>() => {
            // SAFETY: an AF_INET node's address is a sockaddr_in of at least the length checked.
            let sin = unsafe { std::ptr::read_unaligned(node.ai_addr.cast::<libc::sockaddr_in>()) };
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            Some(SocketAddr::new(ip.into(), port))
        }
        libc::AF_INET6 if len >= size_of::<libc::sockaddr_in6>() => {
            // SAFETY: an AF_INET6 node's address is a sockaddr_in6 of at least the length
            // checked.
            let sin6 =
                unsafe { std::ptr::read_unaligned(node.ai_addr.cast::<libc::sockaddr_in6>()) };
            let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
            Some(SocketAddrV6::new(ip, port, 0, sin6.sin6_scope_id).into())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(addr: &str) -> SocketAddr {
        addr.parse().expect("an address")
    }

    #[test]
    fn a_family_that_fails_leaves_the_other_s_addresses() {
        let again = || Err(LookupError::Failed("Try again".into()));
        let v4 = || Ok(vec![at("192.0.2.1:443")]);
        let v6 = || Ok(vec![at("[2001:db8::1]:443")]);
        assert_eq!(merge(v4(), again()), v4());
        assert_eq!(merge(again(), v6()), v6());
        assert_eq!(
            merge(v4(), v6()),
            Ok(vec![at("192.0.2.1:443"), at("[2001:db8::1]:443")])
        );
        assert_eq!(merge(v4(), Err(LookupError::TimedOut)), v4());
    }

    #[tokio::test(start_paused = true)]
    async fn ipv6_is_waited_for_only_while_ipv4_has_no_answer() {
        let slow = |found: Found| async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            found
        };
        let v4 = vec![at("192.0.2.1:443")];
        let v6 = vec![at("[2001:db8::1]:443")];
        let start = Instant::now();
        let again = Err(LookupError::Failed("Try again".into()));
        let found = ipv4_first(async { Ok(v4.clone()) }, slow(again)).await;
        assert_eq!(found, Ok(v4));
        assert!(start.elapsed() < Duration::from_secs(1));
        let none = Err(LookupError::NoAddress("no IPv4".into()));
        let found = ipv4_first(async { none }, slow(Ok(v6.clone()))).await;
        assert_eq!(found, Ok(v6));
    }

    #[test]
    fn when_both_fail_the_cause_is_said() {
        let none = |said: &str| Err(LookupError::NoAddress(said.into()));
        let again = || Err(LookupError::Failed("Try again".into()));
        let gone = || Err(LookupError::NoName("Name does not resolve".into()));
        assert_eq!(merge(none("no IPv4"), again()), again());
        assert_eq!(merge(again(), none("no IPv6")), again());
        assert_eq!(merge(gone(), gone()), gone());
        assert_eq!(
            merge(Err(LookupError::TimedOut), none("x")),
            Err(LookupError::TimedOut)
        );
    }

    #[test]
    fn resolver_codes_say_what_was_answered() {
        let said = |e: &LookupError| !e.to_string().is_empty();
        let gone = LookupError::from_code(libc::EAI_NONAME);
        assert!(
            matches!(gone, LookupError::NoName(_)) && said(&gone),
            "{gone:?}"
        );
        let none = LookupError::from_code(libc::EAI_NODATA);
        assert!(
            matches!(none, LookupError::NoAddress(_)) && said(&none),
            "{none:?}"
        );
        let again = LookupError::from_code(libc::EAI_AGAIN);
        assert!(
            matches!(again, LookupError::Failed(_)) && said(&again),
            "{again:?}"
        );
    }

    #[test]
    fn messages_keep_what_the_self_test_reads() {
        let failed = LookupError::Failed("Try again".into()).message("github.com");
        assert_eq!(failed, "DNS lookup for github.com failed: Try again");
        let timed = LookupError::TimedOut.message("github.com");
        assert!(timed.ends_with("timed out"), "{timed}");
    }

    #[tokio::test]
    async fn localhost_resolves_through_the_system_s_resolver() {
        let addrs = lookup("localhost", 8080, Duration::from_secs(5))
            .await
            .expect("localhost");
        assert!(addrs.contains(&at("127.0.0.1:8080")), "{addrs:?}");
        assert!(addrs.iter().all(|a| a.ip().is_loopback()), "{addrs:?}");
    }
}
