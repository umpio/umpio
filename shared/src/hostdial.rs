//! Apple's `container`: a VM leaves through macOS's NAT, which translates only out of the
//! Mac's primary interface, so a host the Mac routes over a VPN never answers. The gate (an
//! address a rule with private access allows, public ones too, `host::leaves_host`) and the
//! vault (the company proxy) have the watcher dial such an address on the Mac instead, over
//! links it keeps open to their `dial.sock`: a dial takes one, names the vetted address on one
//! line (`dial 10.10.0.8:443`), and reads one answer line (`ok`, `refused …`, `failed …`)
//! before the link carries the connection. One dial per link.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;

/// What the watcher answers for one of the Mac's own addresses (`cli/src/hostdial.rs`).
pub const OWN_ADDRESS: &str = "this Mac's own address";

/// How long a connection waits for a link before it fails (the watcher opens new ones within
/// a tick of the container starting, and one at once after each that is used).
const WAIT: Duration = Duration::from_secs(8);
/// Idle links kept; the watcher holds fewer.
const IDLE: usize = 16;

/// Links the watcher opened, oldest first, waiting to carry a connection.
#[derive(Default)]
pub struct Idle {
    links: Mutex<VecDeque<UnixStream>>,
    ready: Notify,
}

impl Idle {
    fn links(&self) -> std::sync::MutexGuard<'_, VecDeque<UnixStream>> {
        self.links.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The oldest link still open.
    fn pop(&self) -> Option<UnixStream> {
        let mut links = self.links();
        while let Some(l) = links.pop_front() {
            if open(&l) {
                return Some(l);
            }
        }
        None
    }

    pub fn push(&self, link: UnixStream) {
        let mut links = self.links();
        links.retain(open);
        if links.len() < IDLE {
            links.push_back(link);
        }
        drop(links);
        self.ready.notify_one();
    }

    /// The oldest open link, waiting up to [`WAIT`] for one.
    pub async fn take(&self) -> Option<UnixStream> {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let ready = self.ready.notified();
            if let Some(l) = self.pop() {
                return Some(l);
            }
            tokio::time::timeout_at(deadline, ready).await.ok()?;
        }
    }
}

/// Idle, a link has nothing to read: one that reads as ended was closed by the host, and one
/// with bytes waiting was not opened by the watcher.
fn open(link: &UnixStream) -> bool {
    matches!(link.try_read(&mut [0u8; 1]), Err(e) if e.kind() == ErrorKind::WouldBlock)
}

/// A pool filled with the links that come on `listener`.
pub fn pool(listener: UnixListener) -> Arc<Idle> {
    let idle = Arc::new(Idle::default());
    let pool = idle.clone();
    tokio::spawn(async move {
        loop {
            if let Ok((link, _)) = listener.accept().await {
                pool.push(link);
            }
        }
    });
    idle
}

/// An answer line's longest; the watcher writes far less.
const MAX_ANSWER: usize = 256;

pub struct HostDial {
    idle: Arc<Idle>,
}

#[derive(Debug, PartialEq)]
pub enum HostDialError {
    /// No link came in time: the watcher isn't running.
    NoLink,
    /// The watcher won't dial the address (this Mac's own, a runtime network): the container
    /// dials it itself, as without a dialer.
    Refused(String),
    /// The watcher tried and couldn't connect.
    Failed(String),
}

impl HostDial {
    /// Dials over the links that come on `listener`.
    pub fn serve(listener: UnixListener) -> Self {
        Self {
            idle: pool(listener),
        }
    }

    /// A connection to `addr` from the Mac, within `timeout` of the link's answer.
    pub async fn dial(
        &self,
        addr: SocketAddr,
        timeout: Duration,
    ) -> Result<UnixStream, HostDialError> {
        let mut link = self.idle.take().await.ok_or(HostDialError::NoLink)?;
        let asked = async {
            link.write_all(format!("dial {addr}\n").as_bytes()).await?;
            answer(&mut link).await
        };
        let line = match tokio::time::timeout(timeout, asked).await {
            Ok(Ok(line)) => line,
            Ok(Err(e)) => return Err(HostDialError::Failed(format!("link to this Mac: {e}"))),
            Err(_) => return Err(HostDialError::Failed("connect timed out".into())),
        };
        match line.split_once(' ').unwrap_or((line.as_str(), "")) {
            ("ok", "") => Ok(link),
            ("refused", why) => Err(HostDialError::Refused(why.into())),
            ("failed", why) => Err(HostDialError::Failed(why.into())),
            _ => Err(HostDialError::Failed(
                "unreadable answer from this Mac".into(),
            )),
        }
    }
}

/// One line, read a byte at a time so nothing after it is taken from the connection.
async fn answer(link: &mut UnixStream) -> std::io::Result<String> {
    let mut line = Vec::new();
    loop {
        let b = link.read_u8().await?;
        if b == b'\n' {
            break;
        }
        if line.len() == MAX_ANSWER {
            return Err(std::io::Error::other("answer too long"));
        }
        line.push(b);
    }
    String::from_utf8(line).map_err(|_| std::io::Error::other("answer not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dialer whose links come from a fake watcher that answers each dial with `answer`,
    /// then sends `hello`; the line it was asked comes back on the channel.
    async fn dialer(
        answer: &'static str,
        hello: &'static [u8],
    ) -> (
        HostDial,
        tokio::sync::mpsc::UnboundedReceiver<String>,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dial.sock");
        let dial = HostDial::serve(UnixListener::bind(&path).unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut link = UnixStream::connect(&path).await.unwrap();
        tokio::spawn(async move {
            let mut asked = Vec::new();
            while let Ok(b) = link.read_u8().await {
                if b == b'\n' {
                    break;
                }
                asked.push(b);
            }
            let _ = tx.send(String::from_utf8(asked).unwrap());
            link.write_all(answer.as_bytes()).await.unwrap();
            link.write_all(hello).await.unwrap();
            let mut rest = Vec::new();
            let _ = link.read_to_end(&mut rest).await;
        });
        (dial, rx, dir)
    }

    const ADDR: &str = "10.10.0.8:443";

    #[tokio::test]
    async fn an_answered_dial_carries_the_connection_from_the_next_byte() {
        let (dial, mut asked, _dir) = dialer("ok\n", b"hello").await;
        let mut conn = dial
            .dial(ADDR.parse().unwrap(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(asked.recv().await.unwrap(), "dial 10.10.0.8:443");
        let mut got = [0u8; 5];
        conn.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
    }

    #[tokio::test]
    async fn a_refusal_and_a_failure_say_why() {
        let (dial, _, _dir) = dialer("refused this Mac's own address\n", b"").await;
        let e = dial
            .dial(ADDR.parse().unwrap(), Duration::from_secs(5))
            .await;
        assert_eq!(
            e.unwrap_err(),
            HostDialError::Refused("this Mac's own address".into())
        );
        let (dial, _, _dir) = dialer("failed connect timed out\n", b"").await;
        let e = dial
            .dial(ADDR.parse().unwrap(), Duration::from_secs(5))
            .await;
        assert_eq!(
            e.unwrap_err(),
            HostDialError::Failed("connect timed out".into())
        );
        let (dial, _, _dir) = dialer("okay\n", b"").await;
        let e = dial
            .dial(ADDR.parse().unwrap(), Duration::from_secs(5))
            .await;
        assert!(matches!(e, Err(HostDialError::Failed(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_watcher_a_dial_fails_as_no_link() {
        let dir = tempfile::tempdir().unwrap();
        let dial = HostDial::serve(UnixListener::bind(dir.path().join("dial.sock")).unwrap());
        let e = dial
            .dial(ADDR.parse().unwrap(), Duration::from_secs(5))
            .await;
        assert_eq!(e.unwrap_err(), HostDialError::NoLink);
    }
}
