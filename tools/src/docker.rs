//! A Docker env's daemon (`docker = true`). `sandbox dockerd` holds Docker's socket from
//! init.sh and starts dockerd at its first connection, with what the kernel it finds needs, so
//! an env that never uses Docker runs no daemon. `runc` (this binary by that name, first on
//! dockerd's `PATH`) refuses an image for another architecture and gives every inner container
//! the env's CA before Docker's runc runs it.
// Only Linux runs them; elsewhere the tests do.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Docker in the tools volume (`env::DOCKER_DIR` on the host): `bin/` from Docker's static
/// build, `cli-plugins/`, `sbin/` with iptables (`legacy/` naming its legacy build `iptables`),
/// and `wrap/runc`, a link to this binary.
pub const DIR: &str = shared::dir!(opt, "docker");
/// Where clients look for Docker's socket.
pub const SOCKET: &str = "/var/run/docker.sock";
/// dockerd's config: the image's own, with what the env needs.
const CONFIG: &str = shared::dir!(run, "docker/daemon.json");
const IMAGE_CONFIG: &str = "/etc/docker/daemon.json";
/// What dockerd and this helper print, capped at [`LOG_CAP`], the one before kept beside it.
const LOG: &str = "/var/log/umpio-dockerd.log";
const LOG_CAP: u64 = 1 << 20;

/// What the kernel under the env needs of dockerd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kernel {
    /// gVisor's netstack has no nftables and no `addrtype` match: Docker's own rules fail, so
    /// its networks are masqueraded with legacy iptables instead.
    Gvisor,
    Linux,
}

/// dockerd's config from the image's (`image`, which may name registries or mirrors): without
/// `hosts`, as the socket comes from here; with umpio's address pools, capped logs and Docker's
/// own store (overlay2 on the volume, which experiment 6 measured on gVisor) unless it names
/// them; on gVisor, without Docker's iptables.
fn config(image: Option<&str>, kernel: Kernel) -> Value {
    let mut c = image
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let Some(o) = c.as_object_mut() else {
        return c;
    };
    o.remove("hosts");
    o.entry("default-address-pools")
        .or_insert_with(|| json!([{ "base": shared::DOCKER_POOL, "size": 24 }]));
    if !o.contains_key("log-driver") {
        o.insert("log-driver".into(), json!("json-file"));
        o.insert(
            "log-opts".into(),
            json!({ "max-size": "10m", "max-file": "3" }),
        );
    }
    if let Some(f) = o
        .entry("features")
        .or_insert_with(|| json!({}))
        .as_object_mut()
    {
        f.entry("containerd-snapshotter").or_insert(json!(false));
    }
    if kernel == Kernel::Gvisor {
        o.insert("iptables".into(), json!(false));
        o.insert("ip6tables".into(), json!(false));
    }
    c
}

/// The uid and gid fields of the user with `uid` in passwd text.
fn gid_of(passwd: &str, uid: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 3 && f[2] == uid)
            .then(|| f[3].parse().ok())
            .flatten()
    })
}

/// The bundle a runc command line creates a container from: `None` for any other command.
/// Global options come first, some with a value; the bundle is `--bundle`, `-b` or the folder
/// it runs in.
fn bundle_of(args: &[String]) -> Option<PathBuf> {
    const WITH_VALUE: [&str; 5] = ["--root", "--log", "--log-format", "--criu", "--rootless"];
    let mut i = 0;
    while let Some(a) = args.get(i).filter(|a| a.starts_with('-')) {
        i += if WITH_VALUE.contains(&a.as_str()) {
            2
        } else {
            1
        };
    }
    if !matches!(args.get(i).map(String::as_str), Some("create" | "run")) {
        return None;
    }
    let mut rest = args[i + 1..].iter();
    while let Some(a) = rest.next() {
        if a == "--bundle" || a == "-b" {
            return rest.next().map(PathBuf::from);
        }
        if let Some(b) = a.strip_prefix("--bundle=") {
            return Some(PathBuf::from(b));
        }
    }
    Some(PathBuf::from("."))
}

/// Whether the container of `bundle` is a build step: BuildKit's runc executor keeps its
/// bundles under its own folder.
fn build_step(bundle: &Path) -> bool {
    bundle.components().any(|c| c.as_os_str() == "buildkit")
}

/// Where images keep their system CA bundle (Debian and Ubuntu, Red Hat, Alpine and others).
const SYSTEM_BUNDLES: [&str; 3] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/cert.pem",
];

/// Where an inner container finds the env's CA bundle: in its `/dev`, a tmpfs. runc makes a
/// file to bind onto where none is, which a build step's layer would keep anywhere else.
const INNER_BUNDLE: &str = "/dev/umpio-ca-bundle.pem";

/// The most of an image's own CA bundle that goes into the one its containers get.
const IMAGE_BUNDLE_CAP: u64 = 4 << 20;

/// `spec` with the env's CA bundle: bound read-only at [`INNER_BUNDLE`], and the variables
/// that name it where the image sets none. Outside a build, also over each system bundle the
/// image holds, for clients that read only that, and over a file the image's own CA variable
/// names (curl's image sets its own bundle), each from the file `source` gives for it: the
/// image's roots and the env's, or none where the image holds no such file. A build step keeps
/// its own, as a bind there makes `update-ca-certificates` fail (a rename onto a mount point).
/// False when the spec isn't one to change.
fn with_ca(spec: &mut Value, build: bool, source: impl Fn(&str) -> Option<String>) -> bool {
    let bind = |at: &str, from: &str| {
        json!({
            "destination": at,
            "type": "bind",
            "source": from,
            "options": ["rbind", "ro", "nosuid", "nodev"],
        })
    };
    let Some(o) = spec.as_object_mut() else {
        return false;
    };
    let own: Vec<String> = o
        .get("process")
        .and_then(|p| p["env"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|v| v.split_once('='))
        .filter(|(name, at)| shared::CA_VARS.contains(name) && at.starts_with('/'))
        .map(|(_, at)| at.to_string())
        .collect();
    let mut at = Vec::new();
    if !build {
        at.extend(SYSTEM_BUNDLES);
        at.extend(own.iter().map(String::as_str));
    }
    let Some(mounts) = o
        .entry("mounts")
        .or_insert_with(|| json!([]))
        .as_array_mut()
    else {
        return false;
    };
    let taken = |p: &str, m: &[Value]| m.iter().any(|m| m["destination"] == p);
    if !taken(INNER_BUNDLE, mounts) {
        mounts.push(bind(INNER_BUNDLE, shared::CA_BUNDLE));
    }
    for p in at {
        if !taken(p, mounts)
            && let Some(from) = source(p)
        {
            mounts.push(bind(p, &from));
        }
    }
    let Some(env) = o
        .get_mut("process")
        .and_then(Value::as_object_mut)
        .map(|p| p.entry("env").or_insert_with(|| json!([])))
        .and_then(Value::as_array_mut)
    else {
        return true;
    };
    for name in shared::CA_VARS {
        let prefix = format!("{name}=");
        if !env
            .iter()
            .any(|v| v.as_str().is_some_and(|v| v.starts_with(&prefix)))
        {
            env.push(json!(format!("{prefix}{INNER_BUNDLE}")));
        }
    }
    true
}

/// The container's root folder as `spec` names it, relative to its bundle.
fn rootfs(spec: &Value, bundle: &Path) -> Option<PathBuf> {
    let root = Path::new(spec["root"]["path"].as_str()?);
    Some(bundle.join(root))
}

/// Give the container a `runc create` or `run` command line (`args`) makes the env's CA, as
/// [`with_ca`] says. Best effort: a spec it can't read or write is left as it is.
fn add_ca(args: &[String]) {
    let Some(bundle) = bundle_of(args) else {
        return;
    };
    let Ok(env_ca) = std::fs::read(shared::CA_BUNDLE) else {
        return;
    };
    let file = bundle.join("config.json");
    let Some(mut spec) = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return;
    };
    let spec = &mut spec;
    let root = rootfs(spec, &bundle);
    let dir = std::fs::canonicalize(&bundle).ok();
    let made = std::cell::Cell::new(0);
    let source = |p: &str| {
        let image = merged(root.as_deref()?, p, &env_ca)?;
        let out = dir.as_ref()?.join(format!("umpio-ca-{}.pem", made.get()));
        std::fs::write(&out, image).ok()?;
        made.set(made.get() + 1);
        out.to_str().map(String::from)
    };
    if !with_ca(spec, build_step(&bundle), source) {
        return;
    }
    let Ok(text) = serde_json::to_vec(spec) else {
        return;
    };
    let next = bundle.join("config.json.umpio");
    if std::fs::write(&next, text).is_ok() && std::fs::rename(&next, &file).is_err() {
        let _ = std::fs::remove_file(&next);
    }
}

/// The image's CA bundle at `path` in its root `root` (its links followed in the root, as the
/// container would) and then the env's (`env_ca`): none where that is no file, or over
/// [`IMAGE_BUNDLE_CAP`]. The image's roots stay, for a CA of its own.
fn merged(root: &Path, path: &str, env_ca: &[u8]) -> Option<Vec<u8>> {
    let at = in_root(root, path)?;
    let m = std::fs::symlink_metadata(&at).ok()?;
    if !m.is_file() || m.len() > IMAGE_BUNDLE_CAP {
        return None;
    }
    let mut text = std::fs::read(&at).ok()?;
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend_from_slice(env_ca);
    Some(text)
}

/// The program a container of `bundle` starts, with its spec `spec`: its first argument, found
/// in the container's root on the container's `PATH` where it names no folder.
fn entry_program(spec: &Value, bundle: &Path) -> Option<PathBuf> {
    let root = rootfs(spec, bundle)?;
    let program = spec["process"]["args"][0].as_str()?;
    if program.contains('/') {
        let cwd = spec["process"]["cwd"].as_str().unwrap_or("/");
        let at = Path::new(cwd).join(program);
        return in_root(&root, at.to_str()?);
    }
    let path = spec["process"]["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(|v| v.strip_prefix("PATH="))
        .unwrap_or("/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");
    path.split(':')
        .filter_map(|dir| in_root(&root, &format!("{dir}/{program}")))
        .find(|p| p.is_file())
}

/// Where `path` is in the container's root `root`, its links followed as the container would
/// (an absolute target from the root, never above it).
fn in_root(root: &Path, path: &str) -> Option<PathBuf> {
    let mut done: Vec<String> = Vec::new();
    let mut todo: std::collections::VecDeque<String> = parts(path).collect();
    let mut links = 0;
    while let Some(part) = todo.pop_front() {
        match part.as_str() {
            "." => continue,
            ".." => {
                done.pop();
                continue;
            }
            _ => {}
        }
        let here: PathBuf = done.iter().chain([&part]).collect();
        let Ok(target) = std::fs::read_link(root.join(&here)) else {
            done.push(part);
            continue;
        };
        links += 1;
        if links > 40 {
            return None;
        }
        let target = target.to_str()?;
        if target.starts_with('/') {
            done.clear();
        }
        for (i, p) in parts(target).enumerate() {
            todo.insert(i, p);
        }
    }
    Some(root.join(done.iter().collect::<PathBuf>()))
}

fn parts(path: &str) -> impl Iterator<Item = String> + '_ {
    path.split('/').filter(|p| !p.is_empty()).map(String::from)
}

/// The architecture an ELF file `head` (its first 20 bytes or more) is for, as Docker names
/// platforms; `None` for a file that isn't ELF (a script) or a machine it doesn't name.
fn elf_platform(head: &[u8]) -> Option<&'static str> {
    if head.get(..4)? != b"\x7fELF" {
        return None;
    }
    let machine = [*head.get(18)?, *head.get(19)?];
    let machine = match head[5] {
        2 => u16::from_be_bytes(machine),
        _ => u16::from_le_bytes(machine),
    };
    Some(match machine {
        3 => "386",
        21 => "ppc64le",
        22 => "s390x",
        40 => "arm",
        62 => "amd64",
        183 => "arm64",
        243 => "riscv64",
        _ => return None,
    })
}

/// The platform of the env, as Docker names it.
fn env_platform() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// Why a `runc create` or `run` command line (`args`) is refused: its container starts a
/// program built for another architecture than the env's, which nothing here emulates (gVisor
/// can't, so no runtime does).
fn foreign_image(args: &[String]) -> Option<String> {
    use std::io::Read;
    let bundle = bundle_of(args)?;
    let spec: Value =
        serde_json::from_slice(&std::fs::read(bundle.join("config.json")).ok()?).ok()?;
    let program = entry_program(&spec, &bundle)?;
    let mut head = [0u8; 20];
    std::fs::File::open(&program)
        .ok()?
        .read_exact(&mut head)
        .ok()?;
    let theirs = elf_platform(&head)?;
    let ours = env_platform();
    (theirs != ours).then(|| {
        format!(
            "the image is for linux/{theirs}, and umpio runs images for the env's platform, \
             linux/{ours}, only: use one built for linux/{ours}"
        )
    })
}

/// Where runc's global options before its command (`args`) send its log, and whether as JSON.
fn log_of(args: &[String]) -> Option<(PathBuf, bool)> {
    let (mut log, mut json) = (None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--log" => log = it.next().map(PathBuf::from),
            "--log-format" => json = it.next().is_some_and(|f| f == "json"),
            "--log-format=json" => json = true,
            "--root" | "--criu" | "--rootless" => {
                it.next();
            }
            a if a.starts_with("--log=") => log = Some(PathBuf::from(&a[6..])),
            a if !a.starts_with('-') => break,
            _ => {}
        }
    }
    log.map(|l| (l, json))
}

/// Say `why` a container can't start where Docker reads it: runc's log, which containerd
/// shows as the error, and stderr.
fn refuse(args: &[String], why: &str) {
    eprintln!("{why}");
    let Some((log, json_format)) = log_of(args) else {
        return;
    };
    let line = if json_format {
        json!({"level": "error", "msg": why}).to_string()
    } else {
        format!("level=error msg={why:?}")
    };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(log)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// `runc`, as Docker's stack runs it: an image for another architecture refused, the CA, then
/// Docker's runc in this process.
#[cfg(target_os = "linux")]
pub fn runc(args: Vec<std::ffi::OsString>) -> std::process::ExitCode {
    use std::os::unix::process::CommandExt;
    let text: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(why) = foreign_image(&text) {
        refuse(&text, &why);
        return std::process::ExitCode::FAILURE;
    }
    add_ca(&text);
    let e = std::process::Command::new(format!("{DIR}/bin/runc"))
        .arg0("runc")
        .args(args)
        .exec();
    eprintln!("sandbox: run Docker's runc: {e}");
    std::process::ExitCode::from(126)
}

#[cfg(not(target_os = "linux"))]
pub fn runc(_args: Vec<std::ffi::OsString>) -> std::process::ExitCode {
    eprintln!("sandbox: runc runs only on Linux");
    std::process::ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
pub use daemon::serve;

#[cfg(not(target_os = "linux"))]
pub fn serve() -> anyhow::Result<()> {
    anyhow::bail!("Docker inside runs only on Linux")
}

#[cfg(target_os = "linux")]
mod daemon {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use shared::identity::vars;

    use super::{CONFIG, DIR, IMAGE_CONFIG, Kernel, LOG, LOG_CAP, SOCKET, config, gid_of};

    /// The log both write to, capped: past [`LOG_CAP`] it moves to `.1` and starts again.
    #[derive(Clone)]
    struct Log(Arc<Mutex<Option<std::fs::File>>>);

    impl Log {
        fn open() -> Log {
            Log(Arc::new(Mutex::new(Self::file(false))))
        }

        fn file(fresh: bool) -> Option<std::fs::File> {
            std::fs::OpenOptions::new()
                .create(true)
                .append(!fresh)
                .write(true)
                .truncate(fresh)
                .open(LOG)
                .ok()
        }

        fn write(&self, bytes: &[u8]) {
            let Ok(mut f) = self.0.lock() else {
                return;
            };
            if f.as_ref()
                .and_then(|f| f.metadata().ok())
                .is_some_and(|m| m.len() > LOG_CAP)
            {
                let _ = std::fs::rename(LOG, format!("{LOG}.1"));
                *f = Self::file(true);
            }
            if let Some(f) = f.as_mut() {
                let _ = f.write_all(bytes);
            }
        }

        fn say(&self, line: &str) {
            self.write(format!("umpio: {line}\n").as_bytes());
        }

        /// Copy what `from` prints into the log until it closes.
        fn follow(&self, mut from: impl Read + Send + 'static) {
            let log = self.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    log.write(&buf[..n]);
                }
            });
        }
    }

    fn kernel() -> Kernel {
        // SAFETY: `uname` fills the struct it is given.
        let mut u: libc::utsname = unsafe { std::mem::zeroed() };
        // SAFETY: as above; the release is a NUL-terminated array within the struct.
        let release = unsafe {
            libc::uname(&mut u);
            std::ffi::CStr::from_ptr(u.release.as_ptr())
        };
        if release.to_string_lossy().contains("gvisor") {
            Kernel::Gvisor
        } else {
            Kernel::Linux
        }
    }

    /// Bind Docker's socket for the env's user (its group) and root, unless a daemon holds it.
    fn bind() -> Result<UnixListener> {
        if UnixStream::connect(SOCKET).is_ok() {
            anyhow::bail!("something already serves {SOCKET}");
        }
        let _ = std::fs::remove_file(SOCKET);
        let listener = UnixListener::bind(SOCKET).with_context(|| format!("bind {SOCKET}"))?;
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let uid = std::env::var(vars::UID).unwrap_or_else(|_| "1000".into());
        let gid = gid_of(&passwd, &uid).unwrap_or(0);
        std::os::unix::fs::chown(SOCKET, Some(0), Some(gid))?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(SOCKET, std::fs::Permissions::from_mode(0o660))?;
        }
        Ok(listener)
    }

    /// Block until a client waits on `listener`.
    fn wait_for_client(listener: &UnixListener) -> Result<()> {
        let mut p = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            // SAFETY: one valid pollfd.
            match unsafe { libc::poll(&mut p, 1, -1) } {
                1.. => return Ok(()),
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
                    if STOPPING.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                }
                _ => {
                    return Err(std::io::Error::last_os_error()).context("wait on Docker's socket");
                }
            }
        }
    }

    /// Turn away the clients waiting on `listener`: a daemon that just failed won't serve them.
    fn turn_away(listener: &UnixListener) {
        if listener.set_nonblocking(true).is_ok() {
            while listener.accept().is_ok() {}
            let _ = listener.set_nonblocking(false);
        }
    }

    /// Run `argv` from Docker's folder, its output to the log.
    fn run(log: &Log, argv: &[&str]) {
        match Command::new(argv[0]).args(&argv[1..]).output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                log.say(&format!("{} failed:", argv.join(" ")));
                log.write(&o.stderr);
            }
            Err(e) => log.say(&format!("{}: {e}", argv[0])),
        }
    }

    /// What the kernel needs before dockerd's first start, once.
    fn prepare(log: &Log, kernel: Kernel) {
        if kernel == Kernel::Gvisor {
            let iptables = format!("{DIR}/sbin/iptables-legacy");
            let rule = |op: &'static str| {
                let pool = shared::DOCKER_POOL;
                [
                    iptables.as_str(),
                    "-t",
                    "nat",
                    op,
                    "POSTROUTING",
                    "-s",
                    pool,
                    "!",
                    "-d",
                    pool,
                    "-j",
                    "MASQUERADE",
                ]
            };
            let has = Command::new(&iptables)
                .args(&rule("-C")[1..])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !has {
                run(log, &rule("-A"));
            }
        }
        // Apple's VM mounts it read-only, and dockerd sets sysctls on inner containers.
        if kernel == Kernel::Linux && read_only(c"/proc/sys") && remount_rw("/proc/sys").is_err() {
            log.say("/proc/sys stays read-only: dockerd may not set an inner container's sysctls");
        }
        delegate_cgroups(log);
    }

    /// Mount `at` read-write again, as a bind mount or as its filesystem.
    fn remount_rw(at: &str) -> std::io::Result<()> {
        let path = std::ffi::CString::new(at)?;
        for flags in [libc::MS_REMOUNT | libc::MS_BIND, libc::MS_REMOUNT] {
            // SAFETY: a valid path; no source, type or data.
            let r = unsafe {
                libc::mount(
                    std::ptr::null(),
                    path.as_ptr(),
                    std::ptr::null(),
                    flags,
                    std::ptr::null(),
                )
            };
            if r == 0 && !read_only(&path) {
                return Ok(());
            }
        }
        Err(std::io::Error::last_os_error())
    }

    fn read_only(path: &std::ffi::CStr) -> bool {
        // SAFETY: `statvfs` fills the struct it is given.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: as above, with a valid path.
        unsafe { libc::statvfs(path.as_ptr(), &mut s) == 0 && s.f_flag & libc::ST_RDONLY != 0 }
    }

    /// On cgroup v2, a cgroup that holds processes can't hand its controllers down, and runc
    /// makes a cgroup per inner container: the env's processes go to a child first, as
    /// Docker's own docker-in-docker does.
    fn delegate_cgroups(log: &Log) {
        let cg = Path::new("/sys/fs/cgroup");
        let control = cg.join("cgroup.subtree_control");
        let Ok(now) = std::fs::read_to_string(&control) else {
            return;
        };
        if !now.trim().is_empty()
            || std::fs::OpenOptions::new()
                .write(true)
                .open(&control)
                .is_err()
        {
            return;
        }
        let init = cg.join("init");
        let _ = std::fs::create_dir_all(&init);
        let procs = std::fs::read_to_string(cg.join("cgroup.procs")).unwrap_or_default();
        for pid in procs.lines() {
            let _ = std::fs::write(init.join("cgroup.procs"), pid);
        }
        let controllers =
            std::fs::read_to_string(cg.join("cgroup.controllers")).unwrap_or_default();
        let enable: Vec<String> = controllers
            .split_whitespace()
            .map(|c| format!("+{c}"))
            .collect();
        if std::fs::write(&control, enable.join(" ")).is_err() {
            log.say("the env's cgroup controllers stay with it: inner containers get no limits");
        }
    }

    /// dockerd while it runs, for [`on_term`].
    static CHILD: AtomicI32 = AtomicI32::new(0);
    static STOPPING: AtomicBool = AtomicBool::new(false);

    /// The env stops (init.sh passes its TERM on): dockerd stops its containers first, so a
    /// database closes its files, and the helper ends once it has.
    extern "C" fn on_term(_: libc::c_int) {
        STOPPING.store(true, Ordering::SeqCst);
        let pid = CHILD.load(Ordering::SeqCst);
        if pid > 0 {
            // SAFETY: `kill` is async-signal-safe.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }

    /// [`on_term`] for TERM and INT, without `SA_RESTART`, so the wait for a client ends.
    fn handle_term() {
        // SAFETY: a handler that makes only async-signal-safe calls.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_term as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
            libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        }
    }

    /// What a daemon killed with its container left in `/run`, which the root filesystem
    /// keeps across a restart: its pid files would name processes of the new start.
    const STALE: [&str; 3] = ["/var/run/docker.pid", "/var/run/docker", "/run/containerd"];

    /// Start dockerd with `listener` as its socket and wait for it to end.
    fn dockerd(log: &Log, listener: &UnixListener, kernel: Kernel) -> Result<()> {
        let image = std::fs::read_to_string(IMAGE_CONFIG).ok();
        if let Some(dir) = Path::new(CONFIG).parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            CONFIG,
            serde_json::to_vec_pretty(&config(image.as_deref(), kernel))?,
        )?;
        // Docker's resolver for its own networks sets rules in each container's namespace,
        // which on gVisor only legacy iptables can.
        let legacy = if kernel == Kernel::Gvisor {
            format!("{DIR}/legacy:")
        } else {
            String::new()
        };
        let path = format!(
            "{DIR}/wrap:{legacy}{DIR}/sbin:{DIR}/bin:{}",
            shared::ROOT_PATH
        );
        let fd = listener.as_raw_fd();
        let mut c = Command::new("/bin/sh");
        // systemd's socket passing: fd 3, and LISTEN_PID naming the process that takes it.
        c.args([
            "-c",
            r#"LISTEN_PID=$$ exec "$0" "$@""#,
            &format!("{DIR}/bin/dockerd"),
            "-H",
            "fd://",
            "--config-file",
            CONFIG,
        ])
        .env("PATH", path)
        .env("LISTEN_FDS", "1")
        .env_remove("LISTEN_FDNAMES")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            c.pre_exec(move || {
                if fd == 3 {
                    let flags = libc::fcntl(3, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = c.spawn().context("start dockerd")?;
        CHILD.store(i32::try_from(child.id()).unwrap_or(0), Ordering::SeqCst);
        if STOPPING.load(Ordering::SeqCst) {
            // SAFETY: as in `on_term`, for a stop that came while it started.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        }
        if let Some(out) = child.stdout.take() {
            log.follow(out);
        }
        if let Some(err) = child.stderr.take() {
            log.follow(err);
        }
        let status = child.wait();
        CHILD.store(0, Ordering::SeqCst);
        log.say(&format!("dockerd ended ({})", status?));
        Ok(())
    }

    pub fn serve() -> Result<()> {
        let log = Log::open();
        let kernel = kernel();
        handle_term();
        for p in STALE {
            let _ = std::fs::remove_dir_all(p).or_else(|_| std::fs::remove_file(p));
        }
        let listener = bind()?;
        log.say(&format!("holding {SOCKET} ({kernel:?})"));
        let mut prepared = false;
        loop {
            wait_for_client(&listener)?;
            if STOPPING.load(Ordering::SeqCst) {
                return Ok(());
            }
            if !prepared {
                prepare(&log, kernel);
                prepared = true;
            }
            let started = Instant::now();
            if let Err(e) = dockerd(&log, &listener, kernel) {
                log.say(&format!("{e:#}"));
            }
            if STOPPING.load(Ordering::SeqCst) {
                return Ok(());
            }
            if started.elapsed() < Duration::from_secs(10) {
                turn_away(&listener);
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// The first 20 bytes of an ELF file for `machine`, little-endian.
    fn elf(machine: u16) -> Vec<u8> {
        let mut h = b"\x7fELF\x02\x01\x01".to_vec();
        h.resize(18, 0);
        h.extend(machine.to_le_bytes());
        h
    }

    #[cfg(unix)]
    #[test]
    fn an_image_for_another_platform_is_refused_by_its_entry_program() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path();
        let root = bundle.join("rootfs");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        let ours = if env_platform() == "arm64" { 183 } else { 62 };
        let theirs = if ours == 183 { 62 } else { 183 };
        std::fs::write(root.join("bin/busybox"), elf(theirs)).unwrap();
        // A link out of the root lands in it, as in the container.
        symlink("/bin/busybox", root.join("usr/bin/sh")).unwrap();
        std::fs::write(root.join("bin/mine"), elf(ours)).unwrap();
        std::fs::write(root.join("bin/script"), "#!/bin/sh\n").unwrap();
        let refused = |args0: &str, env: &str| {
            let spec = json!({
                "root": {"path": "rootfs"},
                "process": {"args": [args0], "env": [env], "cwd": "/"},
            });
            std::fs::write(bundle.join("config.json"), spec.to_string()).unwrap();
            foreign_image(&args(&format!("create --bundle {} id", bundle.display())))
        };
        let why = refused("sh", "PATH=/usr/bin").unwrap();
        assert!(why.contains(&format!("linux/{}", env_platform())), "{why}");
        assert!(refused("/usr/bin/sh", "").is_some());
        assert!(refused("../../usr/bin/sh", "").is_some());
        assert_eq!(refused("mine", "PATH=/nowhere:/bin"), None);
        assert_eq!(refused("script", "PATH=/bin"), None);
        assert_eq!(refused("missing", "PATH=/bin"), None);
        // Only a container's start is looked at.
        assert_eq!(foreign_image(&args("start id")), None);
    }

    #[test]
    fn an_elf_files_platform_is_read_in_its_byte_order() {
        assert_eq!(elf_platform(&elf(62)), Some("amd64"));
        assert_eq!(elf_platform(&elf(183)), Some("arm64"));
        let mut s390 = elf(0);
        s390[5] = 2;
        s390[18..20].copy_from_slice(&22u16.to_be_bytes());
        assert_eq!(elf_platform(&s390), Some("s390x"));
        assert_eq!(elf_platform(b"#!/bin/sh\nexec true\n"), None);
        assert_eq!(elf_platform(&elf(62)[..10]), None);
    }

    #[test]
    fn a_refusal_goes_to_the_log_runc_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.json");
        let line = format!(
            "--root /r --log {} --log-format json create id",
            log.display()
        );
        refuse(&args(&line), "the image is for linux/amd64");
        let got: Value =
            serde_json::from_str(std::fs::read_to_string(&log).unwrap().trim()).unwrap();
        assert_eq!(
            got,
            json!({"level": "error", "msg": "the image is for linux/amd64"})
        );
        assert_eq!(
            log_of(&args("--log=/l create id")),
            Some(("/l".into(), false))
        );
        assert_eq!(log_of(&args("create --log /l id")), None);
        assert_eq!(log_of(&args("--root /r start id")), None);
    }

    #[test]
    fn the_bundle_is_read_only_from_a_create_or_run_after_the_global_options() {
        let b = |s: &str| bundle_of(&args(s));
        assert_eq!(
            b("--root /run/runc --log /x.log --log-format json create --bundle /b/c id"),
            Some(PathBuf::from("/b/c"))
        );
        assert_eq!(
            b("--systemd-cgroup run -b /b id"),
            Some(PathBuf::from("/b"))
        );
        assert_eq!(b("create --bundle=/b id"), Some(PathBuf::from("/b")));
        assert_eq!(b("run --detach id"), Some(PathBuf::from(".")));
        assert_eq!(b("start id"), None);
        // A value of a global option is no command.
        assert_eq!(b("--root create start create"), None);
        assert_eq!(b("--log run delete run"), None);
        assert_eq!(b(""), None);
    }

    #[test]
    fn a_build_step_is_one_of_buildkits_bundles() {
        assert!(build_step(Path::new(
            "/var/lib/docker/buildkit/executor/abc"
        )));
        assert!(!build_step(Path::new(
            "/run/docker/containerd/daemon/io.containerd.runtime.v2.task/moby/abc"
        )));
        assert!(!build_step(Path::new("/var/lib/docker/buildkitx/abc")));
    }

    #[test]
    fn a_container_gets_the_bundle_and_the_variables_the_image_lacks() {
        let mut spec = json!({
            "root": { "path": "rootfs" },
            "process": { "env": ["PATH=/bin", "SSL_CERT_FILE=/own.pem"] },
            "mounts": [{ "destination": "/proc", "type": "proc", "source": "proc" }],
        });
        let source =
            |p: &str| (p == "/etc/ssl/certs/ca-certificates.crt").then(|| "/merged.pem".into());
        assert!(with_ca(&mut spec, false, source));
        let at: Vec<&str> = spec["mounts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["destination"].as_str())
            .collect();
        assert_eq!(
            at,
            ["/proc", INNER_BUNDLE, "/etc/ssl/certs/ca-certificates.crt"]
        );
        let env: Vec<&str> = spec["process"]["env"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(env.contains(&"SSL_CERT_FILE=/own.pem"), "{env:?}");
        assert!(!env.contains(&format!("SSL_CERT_FILE={INNER_BUNDLE}").as_str()));
        assert!(env.contains(&format!("NODE_EXTRA_CA_CERTS={INNER_BUNDLE}").as_str()));
        assert_eq!(env.len(), 2 + shared::CA_VARS.len() - 1);
        // Run again, nothing is added twice.
        let before = spec.clone();
        assert!(with_ca(&mut spec, false, source));
        assert_eq!(spec, before);
        let bind = &spec["mounts"][1];
        assert_eq!(bind["source"], shared::CA_BUNDLE);
        assert_eq!(bind["options"], json!(["rbind", "ro", "nosuid", "nodev"]));
        assert_eq!(spec["mounts"][2]["source"], "/merged.pem");
    }

    #[test]
    fn a_bundle_the_images_own_variable_names_gets_the_envs_too() {
        let spec = || {
            json!({
                "root": { "path": "rootfs" },
                "process": { "env": ["CURL_CA_BUNDLE=/cacert.pem", "HOME=/etc/ssl/cert.pem"] },
            })
        };
        let at = |build: bool| {
            let mut s = spec();
            let source =
                |p: &str| (p != "/etc/ssl/certs/ca-certificates.crt").then(|| format!("{p}.m"));
            assert!(with_ca(&mut s, build, source));
            let mounts: Vec<String> = s["mounts"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|m| m["destination"].as_str().map(String::from))
                .collect();
            (mounts, s["process"]["env"][0].clone())
        };
        let (running, kept) = at(false);
        assert_eq!(
            running,
            [
                INNER_BUNDLE,
                "/etc/pki/tls/certs/ca-bundle.crt",
                "/etc/ssl/cert.pem",
                "/cacert.pem"
            ]
        );
        assert_eq!(kept, "CURL_CA_BUNDLE=/cacert.pem");
        // A build step keeps the image's file, as it keeps the system bundles.
        assert_eq!(at(true).0, [INNER_BUNDLE]);
    }

    #[test]
    fn a_build_step_keeps_its_system_bundle() {
        let mut spec = json!({ "root": { "path": "/r" }, "process": {} });
        assert!(with_ca(&mut spec, true, |p| Some(p.into())));
        assert_eq!(spec["mounts"].as_array().unwrap().len(), 1);
        assert_eq!(spec["mounts"][0]["destination"], INNER_BUNDLE);
        assert_eq!(
            spec["process"]["env"].as_array().unwrap().len(),
            shared::CA_VARS.len()
        );
        assert!(!with_ca(&mut json!([]), false, |p| Some(p.into())));
    }

    #[cfg(unix)]
    #[test]
    fn an_images_bundle_keeps_its_roots_and_gets_the_envs() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        std::fs::create_dir_all(r.join("etc/pki/ca-trust/extracted/pem")).unwrap();
        std::fs::create_dir_all(r.join("etc/pki/tls/certs")).unwrap();
        std::fs::write(r.join("etc/pki/ca-trust/extracted/pem/tls.pem"), "IMAGE").unwrap();
        // UBI's bundle is a link, absolute, resolved in the image's root.
        symlink(
            "/etc/pki/ca-trust/extracted/pem/tls.pem",
            r.join("etc/pki/tls/certs/ca-bundle.crt"),
        )
        .unwrap();
        let got = merged(r, "/etc/pki/tls/certs/ca-bundle.crt", b"ENV\n").unwrap();
        assert_eq!(got, b"IMAGE\nENV\n");
        // A link out of the root stays in it; a folder or a missing file is no bundle.
        symlink("/../../../etc/hosts", r.join("etc/ssl.pem")).unwrap();
        assert_eq!(merged(r, "/etc/ssl.pem", b"ENV"), None);
        assert_eq!(merged(r, "/etc/pki", b"ENV"), None);
        assert_eq!(merged(r, "/etc/none.pem", b"ENV"), None);
        let big = vec![b'x'; IMAGE_BUNDLE_CAP as usize + 1];
        std::fs::write(r.join("etc/big.pem"), big).unwrap();
        assert_eq!(merged(r, "/etc/big.pem", b"ENV"), None);
    }

    #[test]
    fn the_root_folder_is_the_bundles_unless_absolute() {
        let spec = json!({ "root": { "path": "rootfs" } });
        assert_eq!(
            rootfs(&spec, Path::new("/b")),
            Some(PathBuf::from("/b/rootfs"))
        );
        let spec = json!({ "root": { "path": "/elsewhere" } });
        assert_eq!(
            rootfs(&spec, Path::new("/b")),
            Some(PathBuf::from("/elsewhere"))
        );
    }

    #[test]
    fn the_daemon_keeps_the_images_config_and_takes_the_socket_from_here() {
        let image = r#"{"hosts":["tcp://0.0.0.0:2375"],"registry-mirrors":["https://m"],
            "log-driver":"local","features":{"containerd-snapshotter":true}}"#;
        let c = config(Some(image), Kernel::Linux);
        assert!(c.get("hosts").is_none());
        assert_eq!(c["registry-mirrors"], json!(["https://m"]));
        assert_eq!(c["log-driver"], "local");
        assert!(c.get("log-opts").is_none());
        assert_eq!(c["features"]["containerd-snapshotter"], true);
        assert_eq!(c["default-address-pools"][0]["base"], shared::DOCKER_POOL);
        assert!(c.get("iptables").is_none());

        for broken in [None, Some("not json"), Some("[1]")] {
            let c = config(broken, Kernel::Gvisor);
            assert_eq!(c["iptables"], false);
            assert_eq!(c["ip6tables"], false);
            assert_eq!(c["log-opts"]["max-size"], "10m");
            assert_eq!(c["features"]["containerd-snapshotter"], false);
        }
    }

    #[test]
    fn the_sockets_group_is_the_users() {
        let passwd = "root:x:0:0::/root:/bin/sh\ndev:x:1000:1001::/home/dev:/bin/bash\nbad:x\n";
        assert_eq!(gid_of(passwd, "1000"), Some(1001));
        assert_eq!(gid_of(passwd, "1002"), None);
    }
}
