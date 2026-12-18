//! A company proxy end to end, against the container runtime this build's instance uses
//! (`umpio-dev`), with its images built (`just images`): `just e2e`. It runs a proxy on this
//! machine that plays squid's defaults (a Basic login, no tunnel to port 22) and inspects TLS
//! for one name, sets it in a home of its own (the instance's config.toml copied in), makes one
//! env there, `e2e-proxy-<pid>`, and removes it again.
//!
//! What only a real env shows: the gate reaching the proxy on this machine from the runtime's
//! network, the login's password resolved here, kept in the vault and sent only to the proxy,
//! plain HTTP in the absolute form, a tunnel by name to a host only the proxy knows, a denied
//! request that never reaches the proxy, a refused tunnel named in the gate's log, the events'
//! `via`, and config.toml's `cas` reaching the gate for an inspecting proxy.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;

const UMPIO: &str = env!("CARGO_BIN_EXE_umpio");
const USER: &str = "e2e";
/// A name no resolver knows: the proxy answers it from a server on this machine.
const PLAIN: &str = "plain.e2e.test";
/// A name no resolver knows, whose TLS the proxy ends with a leaf of its own CA.
const INSPECTED: &str = "inspected.e2e.test";
/// The one public host the proxy opens a tunnel to.
const PUBLIC: &str = "pypi.org";

/// The password's variable and value, named for this run: the vault keeps a ref's value until
/// it is locked, so a name another run used would bring that run's value.
fn password() -> (String, String) {
    let pid = std::process::id();
    (format!("E2E_PROXY_PW_{pid}"), format!("e2e-proxy-pw-{pid}"))
}

/// The instance's config.toml, which names its runtime, VM and images.
fn instance_config() -> PathBuf {
    if let Some(home) = std::env::var_os("UMPIO_HOME") {
        return PathBuf::from(home).join("config/config.toml");
    }
    let base = std::env::var_os("XDG_CONFIG_HOME").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap()).join(".config"),
        PathBuf::from,
    );
    base.join("umpio-dev/config.toml")
}

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        let from = instance_config();
        let config = std::fs::read_to_string(&from)
            .unwrap_or_else(|e| panic!("{} ({e}): run `umpio setup` first", from.display()));
        std::fs::create_dir_all(home.config().parent().unwrap()).unwrap();
        std::fs::write(home.config(), config).unwrap();
        home
    }

    fn config(&self) -> PathBuf {
        self.0.path().join("config/config.toml")
    }

    fn umpio(&self, args: &[&str]) -> Output {
        Command::new(UMPIO)
            .args(args)
            .env("UMPIO_HOME", self.0.path())
            .envs([password()])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// stdout and stderr of a run that must have exited with `code`.
    fn said(&self, args: &[&str], code: i32) -> String {
        let out = self.umpio(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(code), "umpio {args:?}:\n{text}");
        text
    }

    /// What `script` prints in `env`, however it exits.
    fn peek(&self, env: &str, script: &str) -> String {
        let out = self.umpio(&["shell", "-e", env, "--", "sh", "-c", script]);
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    /// config.toml's `cas` with `pem` added.
    fn trust(&self, pem: &Path) {
        let text = std::fs::read_to_string(self.config()).unwrap();
        let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
        let cas = doc
            .entry("cas")
            .or_insert_with(|| toml_edit::value(toml_edit::Array::new()));
        cas.as_array_mut().unwrap().push(pem.display().to_string());
        std::fs::write(self.config(), doc.to_string()).unwrap();
    }
}

/// Removes the env however the test ends.
struct Env<'a>(&'a Home, String);

impl Drop for Env<'_> {
    fn drop(&mut self) {
        let _ = self.0.umpio(&["rm", "-e", &self.1, "--yes"]);
    }
}

/// A server on this machine answering `plain <path>`, and the request heads it read.
fn plain_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let Ok(head) = read_head(&mut conn) else {
                continue;
            };
            let path = head.split(' ').nth(1).unwrap_or("").to_string();
            log.lock().unwrap().push(head);
            let body = format!("plain {path}");
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, seen)
}

fn read_head(s: &mut impl Read) -> std::io::Result<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
        if head.len() > 64 * 1024 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The test's company proxy. Every request needs the login; a tunnel to port 22 is refused
/// (403), one to [`PUBLIC`] opened, one to [`INSPECTED`] ended here with a leaf of `ca` and
/// answered `inspected <path>`; plain HTTP to [`PLAIN`] goes to the plain server. Nothing
/// else is dialed, so it is no open proxy while it listens on every interface.
struct Proxy {
    port: u16,
    heads: Arc<Mutex<Vec<String>>>,
}

struct Pki {
    ca_pem: String,
    tls: Arc<rustls::ServerConfig>,
}

fn pki() -> Pki {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "e2e Inspection CA");
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(params, ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec![INSPECTED.into()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap();
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![leaf.der().clone()], key)
    .unwrap();
    Pki {
        ca_pem: ca.pem(),
        tls: Arc::new(tls),
    }
}

impl Proxy {
    fn start(plain: u16, tls: Arc<rustls::ServerConfig>) -> Proxy {
        // Every interface: the gate reaches this machine at the runtime's gateway.
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let log = heads.clone();
        let (user, pw) = (USER, password().1);
        let login = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pw}"))
        );
        std::thread::spawn(move || {
            for tcp in listener.incoming().flatten() {
                let (log, login, tls) = (log.clone(), login.clone(), tls.clone());
                std::thread::spawn(move || serve(tcp, &login, plain, &tls, &log));
            }
        });
        Proxy { port, heads }
    }

    fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }

    fn lines(&self) -> Vec<String> {
        self.heads()
            .iter()
            .map(|h| h.lines().next().unwrap_or("").to_string())
            .collect()
    }
}

const REFUSED: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn serve(
    mut tcp: TcpStream,
    login: &str,
    plain: u16,
    tls: &Arc<rustls::ServerConfig>,
    log: &Mutex<Vec<String>>,
) {
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(head) = read_head(&mut tcp) else {
        return;
    };
    log.lock().unwrap().push(head.clone());
    if header(&head, "proxy-authorization") != Some(login) {
        let _ = tcp.write_all(
            b"HTTP/1.1 407 Proxy Authentication Required\r\n\
              Proxy-Authenticate: Basic realm=\"e2e\"\r\n\
              Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let mut line = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (line.next().unwrap_or(""), line.next().unwrap_or(""));
    if method == "CONNECT" {
        return tunnel(tcp, target, tls, log);
    }
    // The gate names the port, as the absolute form may.
    let rest = target.strip_prefix("http://").unwrap_or("");
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if !matches!(authority.strip_prefix(PLAIN), Some("" | ":80")) {
        let _ = tcp.write_all(REFUSED);
        return;
    }
    let path = if path.is_empty() { "/" } else { path };
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    for l in head.lines().skip(1).filter(|l| !l.is_empty()) {
        let name = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "proxy-authorization" | "proxy-connection" | "connection"
        ) {
            request.push_str(&format!("{l}\r\n"));
        }
    }
    request.push_str("Connection: close\r\n\r\n");
    let Ok(mut up) = TcpStream::connect(("127.0.0.1", plain)) else {
        return;
    };
    let mut resp = Vec::new();
    if up.write_all(request.as_bytes()).is_ok() && up.read_to_end(&mut resp).is_ok() {
        // The plain server's answer closes the connection, so one request is all it takes.
        let _ = tcp.write_all(&resp);
    }
}

fn tunnel(
    mut tcp: TcpStream,
    target: &str,
    tls: &Arc<rustls::ServerConfig>,
    log: &Mutex<Vec<String>>,
) {
    let established = b"HTTP/1.1 200 Connection established\r\n\r\n";
    if target == format!("{INSPECTED}:443") {
        let _ = tcp.write_all(established);
        let conn = rustls::ServerConnection::new(tls.clone()).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp);
        let Ok(head) = read_head(&mut tls) else {
            return;
        };
        log.lock().unwrap().push(head.clone());
        let path = head.split(' ').nth(1).unwrap_or("").to_string();
        let body = format!("inspected {path}");
        let _ = write!(
            tls,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tls.conn.send_close_notify();
        let _ = tls.flush();
        return;
    }
    if target != format!("{PUBLIC}:443") {
        let _ = tcp.write_all(REFUSED);
        return;
    }
    let Ok(up) = TcpStream::connect((PUBLIC, 443)) else {
        let _ = tcp.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let _ = tcp.write_all(established);
    let (mut down_to, mut down_from) = (tcp.try_clone().unwrap(), up.try_clone().unwrap());
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut down_from, &mut down_to);
        let _ = down_to.shutdown(Shutdown::Write);
    });
    let (mut tcp, mut up) = (tcp, up);
    let _ = std::io::copy(&mut tcp, &mut up);
    let _ = up.shutdown(Shutdown::Write);
}

/// The gate's events of `env` that name `host`, as JSON.
fn events(home: &Home, env: &str, host: &str) -> Vec<serde_json::Value> {
    let out = home.said(&["logs", "-e", env], 0);
    BufReader::new(out.as_bytes())
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .filter(|e| e["host"] == host)
        .collect()
}

#[test]
#[ignore = "needs a container runtime and umpio's images; run with `just e2e`"]
fn an_env_behind_a_company_proxy_reaches_only_what_it_allows_and_through_the_proxy() {
    let (plain_port, plain_seen) = plain_server();
    let pki = pki();
    let proxy = Proxy::start(plain_port, pki.tls.clone());
    let home = Home::new();
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("inspection.pem");
    std::fs::write(&ca, &pki.ca_pem).unwrap();
    let (var, pw) = password();

    let url = format!("http://host.docker.internal:{}", proxy.port);
    home.said(&["proxy", "set", &url], 0);
    let pw_ref = format!("env:{var}");
    home.said(
        &["proxy", "login", "--username", USER, "--password", &pw_ref],
        0,
    );

    let env = Env(&home, format!("e2e-proxy-{}", std::process::id()));
    let name = env.1.as_str();
    home.said(&["init", "--virtual", "--name", name, "--yes"], 0);
    for host in [PLAIN, PUBLIC, INSPECTED] {
        home.said(&["allow", "-e", name, host], 0);
    }
    let tunnel = ["--port", "22", "--tunnel", "--force"];
    home.said(
        &[&["allow", "-e", name, "github.com"][..], &tunnel].concat(),
        0,
    );

    // Plain HTTP goes in the absolute form, with the login for the proxy only.
    let got = home.peek(name, &format!("curl -sS http://{PLAIN}/hello"));
    assert_eq!(got.trim(), "plain /hello", "{got}");
    let lines = proxy.lines();
    assert!(
        lines.contains(&format!("GET http://{PLAIN}:80/hello HTTP/1.1")),
        "{lines:?}"
    );
    let seen = plain_seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .all(|h| header(h, "proxy-authorization").is_none()),
        "{seen:?}"
    );

    // HTTPS goes in a tunnel by name, and the gate still inspects it.
    let code = home.peek(
        name,
        &format!("curl -sS -o /dev/null -w '%{{http_code}}' https://{PUBLIC}/simple/"),
    );
    assert_eq!(code.trim(), "200", "{code}");
    assert!(
        proxy
            .lines()
            .contains(&format!("CONNECT {PUBLIC}:443 HTTP/1.1")),
        "{:?}",
        proxy.lines()
    );

    // A denied request is the gate's 403 and never reaches the proxy.
    let denied = home.peek(
        name,
        "curl -sS -o /dev/null -w '%{http_code}' https://example.com/",
    );
    assert_eq!(denied.trim(), "403", "{denied}");
    assert!(
        proxy.heads().iter().all(|h| !h.contains("example.com")),
        "{:?}",
        proxy.lines()
    );

    // The proxy refuses a tunnel to port 22, and the gate's log says it was the proxy.
    let _ = home.peek(
        name,
        "timeout 20 bash -c 'exec 3<>/dev/tcp/github.com/22 && head -c 64 <&3' || true",
    );
    assert!(
        proxy
            .lines()
            .contains(&"CONNECT github.com:22 HTTP/1.1".to_string()),
        "{:?}",
        proxy.lines()
    );
    let log = home.said(&["logs", "-e", name], 0);
    assert!(log.contains("refused github.com:22"), "{log}");

    // An inspecting proxy's CA: refused, naming `cas`, until config.toml trusts it.
    let refused = home.peek(name, &format!("curl -sS https://{INSPECTED}/x"));
    assert!(refused.contains("cas"), "{refused}");
    home.trust(&ca);
    home.said(&["up", "-e", name], 0);
    let got = home.peek(name, &format!("curl -sS https://{INSPECTED}/x"));
    assert_eq!(got.trim(), "inspected /x", "{got}");

    // The env never holds the login's password, and what it reached went through the proxy.
    let held = home.peek(name, "env; cat /run/umpio/* 2>/dev/null");
    assert!(!held.contains(&pw), "{held}");
    for host in [PLAIN, PUBLIC, INSPECTED] {
        let seen = events(&home, name, host);
        let passed: Vec<_> = seen
            .iter()
            .filter(|e| e["status"].as_u64().is_some_and(|s| s < 400))
            .collect();
        assert!(
            !passed.is_empty() && passed.iter().all(|e| e["via"] == "proxy"),
            "{host}: {seen:?}"
        );
    }
}
