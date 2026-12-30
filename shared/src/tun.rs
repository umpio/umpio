//! The point-to-point link of a dev container without a network card (Linux, feature `tun`):
//! a tun device whose packets travel, framed (`frame`), over a unix socket. The gate's end
//! listens; the dev's end connects to it on a volume it mounts read-only, or on Apple listens
//! too, for the host to join the two. Both ends are the same code with the addresses swapped,
//! configured over netlink (gVisor refuses the interface ioctls), so no `ip` is needed in an
//! image.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::frame::{self, Decoder};

/// The gate's end of the link.
pub const GATE_ADDR: Ipv4Addr = crate::LINK_GATE;
/// The dev's end of the link.
pub const DEV_ADDR: Ipv4Addr = crate::LINK_DEV;
pub const NAME: &str = "tun0";
/// The link is a local socket, not a wire: a large MTU takes fewer packets, and gVisor's
/// netstack moves about 20 times as much at 65000 as at 1400.
pub const MTU: usize = 65000;

const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
const IFF_TUN: libc::c_short = 0x0001;
const IFF_NO_PI: libc::c_short = 0x1000;

#[repr(C)]
struct IfReq {
    name: [u8; libc::IFNAMSIZ],
    data: [u8; 24],
}

fn check(rc: libc::c_int, what: &str) -> io::Result<()> {
    if rc < 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(e.kind(), format!("{what}: {e}")));
    }
    Ok(())
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_string())
}

/// Create tun device `name` with address `addr`, point-to-point to `peer`, at [`MTU`], and
/// bring it up.
pub fn create(name: &str, addr: Ipv4Addr, peer: Ipv4Addr) -> io::Result<File> {
    let tun = open_tun()?;
    let bytes = name.as_bytes();
    if bytes.len() >= libc::IFNAMSIZ || bytes.contains(&0) {
        return Err(invalid("interface name"));
    }
    let mut req = IfReq {
        name: [0; libc::IFNAMSIZ],
        data: [0; 24],
    };
    req.name[..bytes.len()].copy_from_slice(bytes);
    req.data[..2].copy_from_slice(&(IFF_TUN | IFF_NO_PI).to_ne_bytes());
    // SAFETY: TUNSETIFF reads and writes one ifreq, which `req` is laid out as.
    check(
        unsafe { libc::ioctl(tun.as_raw_fd(), TUNSETIFF as _, &mut req) },
        "TUNSETIFF",
    )?;
    let index = index_of(name)?;
    let nl = Netlink::open()?;
    nl.call(&netlink::link_up(index, MTU as u32), "bring up")?;
    nl.call(&netlink::address(index, addr, peer), "set address")?;
    Ok(tun)
}

fn open_tun() -> io::Result<File> {
    let path = Path::new("/dev/net/tun");
    if !path.exists() {
        std::fs::create_dir_all("/dev/net")?;
        let c = c"/dev/net/tun";
        // SAFETY: valid NUL-terminated path; mode and device number are plain integers.
        let rc = unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(10, 200)) };
        check(rc, "mknod /dev/net/tun")?;
    }
    OpenOptions::new().read(true).write(true).open(path)
}

fn index_of(name: &str) -> io::Result<u32> {
    let c = std::ffi::CString::new(name).map_err(|_| invalid("interface name"))?;
    // SAFETY: `c` is a valid NUL-terminated string for the call's duration.
    match unsafe { libc::if_nametoindex(c.as_ptr()) } {
        0 => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no interface {name}: {}", io::Error::last_os_error()),
        )),
        i => Ok(i),
    }
}

/// Route everything not on another link through `dev`.
pub fn default_route(dev: &str) -> io::Result<()> {
    let index = index_of(dev)?;
    Netlink::open()?.call(&netlink::default_route(index), "add default route")
}

/// A route netlink socket, for one request at a time.
struct Netlink {
    fd: OwnedFd,
    seq: std::cell::Cell<u32>,
}

impl Netlink {
    fn open() -> io::Result<Self> {
        // SAFETY: plain socket call; the fd is owned below.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            )
        };
        check(fd, "netlink socket")?;
        Ok(Netlink {
            // SAFETY: `fd` is a fresh, valid descriptor nothing else owns.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            seq: std::cell::Cell::new(0),
        })
    }

    /// Send `msg` (a request built by [`netlink`], its sequence number filled in here) and
    /// wait for the kernel's answer: an error it names is `what`'s.
    fn call(&self, msg: &[u8], what: &str) -> io::Result<()> {
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        let mut msg = msg.to_vec();
        msg[8..12].copy_from_slice(&seq.to_ne_bytes());
        // SAFETY: `msg` is valid for its length; the kernel is the destination of an unbound
        // netlink socket's send.
        let n = unsafe { libc::send(self.fd.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) };
        if n < 0 {
            return check(-1, what);
        }
        let mut buf = vec![0u8; 8192];
        loop {
            // SAFETY: `buf` is valid for writes of its length.
            let n =
                unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(io::Error::new(e.kind(), format!("{what}: {e}")));
            }
            let n = usize::try_from(n).unwrap_or(0);
            if let Some(errno) = netlink::ack(&buf[..n], seq) {
                return match errno {
                    0 => Ok(()),
                    e => {
                        let e = io::Error::from_raw_os_error(e);
                        Err(io::Error::new(e.kind(), format!("{what}: {e}")))
                    }
                };
            }
        }
    }
}

/// Route netlink requests as `ip` sends them, and the acknowledgment that answers one.
mod netlink {
    use std::net::Ipv4Addr;

    const HEADER: usize = 16;
    const NLMSG_ERROR: u16 = 2;
    const RTM_NEWLINK: u16 = 16;
    const RTM_NEWADDR: u16 = 20;
    const RTM_NEWROUTE: u16 = 24;
    const NLM_F_REQUEST: u16 = 0x1;
    const NLM_F_ACK: u16 = 0x4;
    const NLM_F_EXCL: u16 = 0x200;
    const NLM_F_CREATE: u16 = 0x400;
    const IFLA_MTU: u16 = 4;
    const IFA_ADDRESS: u16 = 1;
    const IFA_LOCAL: u16 = 2;
    const RTA_OIF: u16 = 4;
    const AF_INET: u8 = libc::AF_INET as u8;
    const IFF_UP: u32 = libc::IFF_UP as u32;
    const RT_TABLE_MAIN: u8 = 254;
    const RTPROT_BOOT: u8 = 3;
    const RT_SCOPE_LINK: u8 = 253;
    const RTN_UNICAST: u8 = 1;

    /// A request of `kind` with `flags`: its header (sequence number 0 until sent), `body`,
    /// then each attribute, every part padded to 4 bytes.
    fn request(kind: u16, flags: u16, body: &[u8], attrs: &[(u16, &[u8])]) -> Vec<u8> {
        let mut m = vec![0u8; HEADER];
        m.extend_from_slice(body);
        for (kind, data) in attrs {
            let len = 4 + data.len();
            m.extend_from_slice(&(len as u16).to_ne_bytes());
            m.extend_from_slice(&kind.to_ne_bytes());
            m.extend_from_slice(data);
            m.resize(m.len().next_multiple_of(4), 0);
        }
        let len = m.len() as u32;
        m[0..4].copy_from_slice(&len.to_ne_bytes());
        m[4..6].copy_from_slice(&kind.to_ne_bytes());
        m[6..8].copy_from_slice(&(flags | NLM_F_REQUEST | NLM_F_ACK).to_ne_bytes());
        m
    }

    /// `ip link set <index> mtu <mtu> up`.
    pub fn link_up(index: u32, mtu: u32) -> Vec<u8> {
        // ifinfomsg: family, pad, type, index, flags, change.
        let mut body = vec![0u8; 4];
        body.extend_from_slice(&index.to_ne_bytes());
        body.extend_from_slice(&IFF_UP.to_ne_bytes());
        body.extend_from_slice(&IFF_UP.to_ne_bytes());
        request(RTM_NEWLINK, 0, &body, &[(IFLA_MTU, &mtu.to_ne_bytes())])
    }

    /// `ip addr add <addr> peer <peer> dev <index>`.
    pub fn address(index: u32, addr: Ipv4Addr, peer: Ipv4Addr) -> Vec<u8> {
        // ifaddrmsg: family, prefix length, flags, scope, index.
        let mut body = vec![AF_INET, 32, 0, 0];
        body.extend_from_slice(&index.to_ne_bytes());
        request(
            RTM_NEWADDR,
            NLM_F_CREATE | NLM_F_EXCL,
            &body,
            &[(IFA_LOCAL, &addr.octets()), (IFA_ADDRESS, &peer.octets())],
        )
    }

    /// `ip route add default dev <index>`.
    pub fn default_route(index: u32) -> Vec<u8> {
        // rtmsg: family, dst len, src len, tos, table, protocol, scope, type, flags.
        let mut body = vec![
            AF_INET,
            0,
            0,
            0,
            RT_TABLE_MAIN,
            RTPROT_BOOT,
            RT_SCOPE_LINK,
            RTN_UNICAST,
        ];
        body.extend_from_slice(&0u32.to_ne_bytes());
        request(
            RTM_NEWROUTE,
            NLM_F_CREATE | NLM_F_EXCL,
            &body,
            &[(RTA_OIF, &index.to_ne_bytes())],
        )
    }

    /// The errno (0 for success) of the acknowledgment of request `seq` among the messages in
    /// `buf`, if one is there.
    pub fn ack(mut buf: &[u8], seq: u32) -> Option<i32> {
        while buf.len() >= HEADER {
            let word = |at: usize| u32::from_ne_bytes(buf[at..at + 4].try_into().unwrap_or([0; 4]));
            let len = word(0) as usize;
            if len < HEADER || len > buf.len() {
                return None;
            }
            let kind = u16::from_ne_bytes([buf[4], buf[5]]);
            if kind == NLMSG_ERROR && word(8) == seq && len >= HEADER + 4 {
                return Some(-(word(HEADER) as i32));
            }
            buf = &buf[len.next_multiple_of(4).min(buf.len())..];
        }
        None
    }
}

/// Bind `path` for the other end's connection, replacing a stale socket, with `mode`.
pub fn listen(path: &Path, mode: u32) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(l)
}

/// Pump packets between `tun` and one connection on `listener` at a time, forever.
pub fn serve(tun: File, listener: UnixListener, only_from: Option<Ipv4Addr>) -> io::Result<()> {
    pump(
        tun,
        || listener.accept().map(|(conn, _)| conn).ok(),
        only_from,
    )
}

const BACKOFF_MIN: Duration = Duration::from_millis(50);
const BACKOFF_MAX: Duration = Duration::from_secs(1);

/// Pump packets between `tun` and a connection to `path`, connected again whenever it ends (a
/// gate starting again binds a new socket there), forever. A connect that fails is told to
/// `failed` once for each kind of error in a row: a gate starting again is gone a moment, a
/// refusal stays.
pub fn serve_connecting(
    tun: File,
    path: &Path,
    mut failed: impl FnMut(&io::Error),
) -> io::Result<()> {
    let mut backoff = BACKOFF_MIN;
    let mut last = None;
    pump(
        tun,
        || loop {
            match UnixStream::connect(path) {
                Ok(conn) => {
                    backoff = BACKOFF_MIN;
                    last = None;
                    return Some(conn);
                }
                Err(e) if last != Some(e.kind()) => {
                    last = Some(e.kind());
                    failed(&e);
                }
                Err(_) => {}
            }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(BACKOFF_MAX);
        },
        None,
    )
}

/// Pump packets between `tun` and one connection from `next` at a time, until it gives none.
/// While no connection is up, packets from the tun are dropped; a connection that ends or
/// sends a bad frame is closed and the next one taken. With `only_from`, a packet from the
/// connection reaches the tun only when it is IPv4 from that address (the gate's end: nothing
/// the sandbox writes may pass as coming from elsewhere).
fn pump(
    tun: File,
    mut next: impl FnMut() -> Option<UnixStream>,
    only_from: Option<Ipv4Addr>,
) -> io::Result<()> {
    let current: Arc<Mutex<Option<UnixStream>>> = Arc::default();
    let reader = tun.try_clone()?;
    let out = current.clone();
    std::thread::spawn(move || tun_to_socket(reader, &out));
    let mut tun = tun;
    while let Some(conn) = next() {
        let Ok(writer) = conn.try_clone() else {
            continue;
        };
        *current.lock().unwrap_or_else(PoisonError::into_inner) = Some(writer);
        socket_to_tun(&conn, &mut tun, only_from);
        // Wakes the writer if it is blocked on this connection, before it is replaced.
        let _ = conn.shutdown(Shutdown::Both);
        *current.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
    Ok(())
}

fn tun_to_socket(mut tun: File, current: &Mutex<Option<UnixStream>>) {
    let mut buf = vec![0u8; 2 + frame::MAX_FRAME];
    loop {
        let n = match tun.read(&mut buf[2..]) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let Ok(head) = frame::header(n) else { continue };
        buf[..2].copy_from_slice(&head);
        let mut guard = current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(s) = guard.as_mut()
            && s.write_all(&buf[..2 + n]).is_err()
        {
            *guard = None;
        }
    }
}

fn socket_to_tun(mut conn: &UnixStream, tun: &mut File, only_from: Option<Ipv4Addr>) {
    let mut d = Decoder::new(MTU);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = match conn.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        d.push(&buf[..n]);
        loop {
            match d.next_frame() {
                // A packet the kernel refuses is dropped, as on a wire.
                Ok(Some(p)) => {
                    if only_from.is_none_or(|src| frame::ipv4_from(p, src)) {
                        let _ = tun.write(p);
                    }
                }
                Ok(None) => break,
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixDatagram;

    /// A tun device as `serve` holds it, and the kernel's end of it: a packet a read.
    fn tun_pair() -> (File, UnixDatagram) {
        let (dev, kernel) = UnixDatagram::pair().unwrap();
        (File::from(OwnedFd::from(dev)), kernel)
    }

    /// An IPv4 packet from `src`, told apart by `tag`.
    fn ipv4(src: Ipv4Addr, tag: u8) -> Vec<u8> {
        let mut p = vec![0u8; 28];
        p[0] = 0x45;
        p[12..16].copy_from_slice(&src.octets());
        p[16..20].copy_from_slice(&GATE_ADDR.octets());
        p[27] = tag;
        p
    }

    fn framed(packets: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in packets {
            frame::encode(p, &mut out).unwrap();
        }
        out
    }

    #[test]
    fn the_gates_end_takes_only_ipv4_from_the_devs_address() {
        let (mut tun, kernel) = tun_pair();
        let (mut host, conn) = UnixStream::pair().unwrap();
        let own = ipv4(DEV_ADDR, 1);
        let spoofed = ipv4(Ipv4Addr::new(10, 0, 0, 9), 2);
        let mut v6 = [0u8; 40];
        v6[0] = 0x60;
        host.write_all(&framed(&[&own, &spoofed, &v6])).unwrap();
        drop(host);
        socket_to_tun(&conn, &mut tun, Some(DEV_ADDR));
        kernel.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 2048];
        let n = kernel.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], own.as_slice());
        assert!(kernel.recv(&mut buf).is_err(), "a second packet passed");
    }

    #[test]
    fn a_frame_over_the_mtu_ends_the_connection() {
        let (mut tun, kernel) = tun_pair();
        let (mut host, conn) = UnixStream::pair().unwrap();
        host.write_all(&framed(&[&vec![0x45; MTU + 1]])).unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            socket_to_tun(&conn, &mut tun, None);
            let _ = done.send(());
        });
        // The host's end stays open: the frame alone ends the connection.
        ended
            .recv_timeout(Duration::from_secs(5))
            .expect("the connection ended");
        kernel.set_nonblocking(true).unwrap();
        assert!(kernel.recv(&mut [0u8; 2048]).is_err(), "a packet passed");
        drop(host);
    }

    #[test]
    fn a_connection_that_ends_while_the_tun_waits_on_it_gives_way_to_the_next() {
        let (tun, kernel) = tun_pair();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("net.sock");
        let listener = listen(&path, 0o600).unwrap();
        std::thread::spawn(move || serve(tun, listener, None));
        // A host that never reads: the tun's packets fill its socket, and the tun's writer
        // waits in its write, then the tun's own queue fills.
        let stuck = UnixStream::connect(&path).unwrap();
        kernel.set_nonblocking(true).unwrap();
        let packet = ipv4(GATE_ADDR, 0);
        let mut refused = 0;
        while refused < 50 {
            if kernel.send(&packet).is_ok() {
                refused = 0;
            } else {
                refused += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        stuck.shutdown(Shutdown::Write).unwrap();
        let mut next = UnixStream::connect(&path).unwrap();
        let p = ipv4(DEV_ADDR, 7);
        next.write_all(&framed(&[&p])).unwrap();
        kernel.set_nonblocking(false).unwrap();
        kernel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = [0u8; 2048];
        let n = kernel
            .recv(&mut buf)
            .expect("the next connection's packet reached the tun");
        assert_eq!(&buf[..n], p.as_slice());
        drop(stuck);
    }

    /// The dev's end on a volume: it connects before the gate listens, and again to the
    /// socket a gate starting again binds in the old one's place.
    #[test]
    fn the_connecting_end_waits_for_the_gate_and_follows_a_new_one() {
        let (tun, kernel) = tun_pair();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("net.sock");
        let at = path.clone();
        let (said, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || serve_connecting(tun, &at, |e| said.send(e.kind()).unwrap()));
        kernel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = [0u8; 2048];
        for tag in [1, 2] {
            std::thread::sleep(Duration::from_millis(200));
            // Its tries while no gate listens are told once: no socket yet, then the old one.
            let refused = [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused];
            assert_eq!(heard.try_recv(), Ok(refused[usize::from(tag - 1)]));
            assert!(heard.try_recv().is_err());
            let gate = listen(&path, 0o666).unwrap();
            let (mut conn, _) = gate.accept().unwrap();
            let p = ipv4(GATE_ADDR, tag);
            conn.write_all(&framed(&[&p])).unwrap();
            let n = kernel
                .recv(&mut buf)
                .expect("the gate's packet reached the tun");
            assert_eq!(&buf[..n], p.as_slice());
            // From the tun to the gate, framed.
            let back = ipv4(DEV_ADDR, tag);
            kernel.send(&back).unwrap();
            let mut got = vec![0u8; 2 + back.len()];
            conn.read_exact(&mut got).unwrap();
            assert_eq!(got, framed(&[&back]));
        }
    }

    #[test]
    fn requests_are_laid_out_as_ip_sends_them() {
        let m = netlink::address(3, DEV_ADDR, GATE_ADDR);
        assert_eq!(m.len(), 16 + 8 + 8 + 8);
        assert_eq!(u32::from_ne_bytes(m[0..4].try_into().unwrap()), 40);
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), 20, "RTM_NEWADDR");
        assert_eq!(
            u16::from_ne_bytes([m[6], m[7]]),
            0x605,
            "request, ack, create, excl"
        );
        assert_eq!(&m[16..20], &[libc::AF_INET as u8, 32, 0, 0]);
        assert_eq!(u32::from_ne_bytes(m[20..24].try_into().unwrap()), 3);
        assert_eq!(&m[24..32], &[8, 0, 2, 0, 169, 254, 1, 2][..], "IFA_LOCAL");
        assert_eq!(&m[32..40], &[8, 0, 1, 0, 169, 254, 1, 1][..], "IFA_ADDRESS");

        let m = netlink::link_up(3, 65000);
        assert_eq!(m.len(), 16 + 16 + 8);
        assert_eq!(&m[16..20], &[0, 0, 0, 0]);
        assert_eq!(
            u32::from_ne_bytes(m[24..28].try_into().unwrap()),
            1,
            "IFF_UP"
        );
        assert_eq!(
            u32::from_ne_bytes(m[28..32].try_into().unwrap()),
            1,
            "changes IFF_UP"
        );
        assert_eq!(u32::from_ne_bytes(m[36..40].try_into().unwrap()), 65000);

        let m = netlink::default_route(3);
        assert_eq!(m.len(), 16 + 12 + 8);
        assert_eq!(&m[16..24], &[libc::AF_INET as u8, 0, 0, 0, 254, 3, 253, 1]);
    }

    #[test]
    fn an_ack_is_read_for_its_request_only() {
        let ack = |seq: u32, errno: i32| {
            let mut m = vec![0u8; 16 + 4 + 16];
            m[0..4].copy_from_slice(&36u32.to_ne_bytes());
            m[4..6].copy_from_slice(&2u16.to_ne_bytes());
            m[8..12].copy_from_slice(&seq.to_ne_bytes());
            m[16..20].copy_from_slice(&(-errno).to_ne_bytes());
            m
        };
        assert_eq!(netlink::ack(&ack(7, 0), 7), Some(0));
        assert_eq!(netlink::ack(&ack(7, libc::EEXIST), 7), Some(libc::EEXIST));
        assert_eq!(netlink::ack(&ack(6, 0), 7), None, "another request's");
        let both = [ack(6, 0), ack(7, libc::EPERM)].concat();
        assert_eq!(netlink::ack(&both, 7), Some(libc::EPERM));
        assert_eq!(netlink::ack(&[1, 2, 3], 7), None);
    }
}
