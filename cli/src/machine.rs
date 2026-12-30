//! umpio's own podman machine on macOS and Windows (Linux runs containers natively): a VM with
//! none of your folders mounted (one made by luoto 0.7 may keep its read-only shares folder), a
//! subordinate ID range large enough to give every env's dev container its own, and gVisor for
//! the dev containers. Podman runs one machine at a time, so
//! starting umpio's stops whichever other machine is running, after asking.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::runtime::Runtime;

/// The machine (and podman connection) the CLI creates.
pub const NAME: &str = shared::identity::NAME;
/// Set once this process made the machine, [`NAME`], whatever the config named before.
static MADE: AtomicBool = AtomicBool::new(false);

/// The machine the CLI uses: [`NAME`], or the one luoto made (`from_luoto::vm`).
pub fn name() -> &'static str {
    match crate::from_luoto::vm() {
        Some(vm) if !MADE.load(Ordering::Relaxed) => vm,
        _ => NAME,
    }
}

/// gVisor release installed into the machine; bump deliberately (it is in the trusted base).
pub const GVISOR_RELEASE: &str = "20261229.0";

/// Where `podman machine start` writes the proxy variables it copies into the VM, for login
/// shells.
const PROXY_ENV: &str = "/etc/profile.d/default-env.sh";
/// Where `release` is unpacked inside the machine, a folder each; `runsc` looks for its helpers
/// beside it. Podman keeps a container's runtime path, so a container runs the release it was
/// made on, whichever is installed later, until `up --recreate`.
fn gvisor_dir(release: &str) -> String {
    format!("{GVISOR_DIRS}{release}")
}
/// What every release's folder starts with.
const GVISOR_DIRS: &str = "/usr/local/lib/gvisor-";
/// Where umpio 0.9.3 and older unpacked their release; their containers' wrapper is in it.
const OLD_GVISOR_DIR: &str = "/usr/local/lib/gvisor";

/// IDs per container user namespace, and how many such ranges the machine's user gets.
pub const ID_RANGE: u32 = 65_536;
const ID_RANGES: u32 = 512;

/// podman machine is how the CLI gets a VM; Linux hosts run containers without one.
pub fn supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// The kernel a plain container is on: the VM's where the runtime has a VM around it.
pub fn kernel() -> &'static str {
    if supported() {
        "the VM's kernel"
    } else {
        "this machine's kernel"
    }
}

/// Whether `connection` is umpio's machine (configured by [`prepare`]).
pub fn is_umpio(connection: Option<&str>) -> bool {
    connection == Some(name())
}

/// Whether the runtime is umpio's VM and the VM is stopped, so nothing in it can be asked
/// about.
pub fn stopped(rt: &Runtime) -> bool {
    is_umpio(rt.connection.as_deref()) && !running(&rt.bin)
}

/// Whether the runtime is umpio's VM and the VM was deleted, taking every env's containers
/// and volumes with it. A listing podman couldn't give is no proof: then it isn't gone.
pub fn gone(rt: &Runtime) -> bool {
    is_umpio(rt.connection.as_deref())
        && machines(&rt.bin).is_some_and(|all| !all.iter().any(|(n, _)| n == name()))
}

/// The oldest Apple `container` supported.
pub const APPLE_MIN: (u32, u32, u32) = (1, 7, 1);

/// Whether Apple's `container` can run here: macOS 26 or later on Apple silicon (also for an
/// Intel build of the CLI under Rosetta).
pub fn apple_host() -> bool {
    let read = |cmd: &str, args: &[&str]| {
        Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    cfg!(target_os = "macos")
        && read("sysctl", &["-n", "hw.optional.arm64"]).as_deref() == Some("1")
        && read("sw_vers", &["-productVersion"]).is_some_and(|v| macos_major(&v) >= Some(26))
}

fn macos_major(version: &str) -> Option<u32> {
    version.split('.').next()?.trim().parse().ok()
}

/// Apple's `container` needs its system service, not a VM: started here when it is stopped.
pub fn ensure_apple_service(rt: &Runtime) -> Result<()> {
    match apple_service(rt) {
        AppleService::Running => Ok(()),
        AppleService::Stopped => start_apple_service(rt, false),
        AppleService::Stuck(networks) => Err(apple_stuck(&networks)),
    }
}

/// How long `container system status` gets: it answers at once unless the service is stuck.
const APPLE_STATUS_LIMIT: Duration = Duration::from_secs(10);
/// How often a start of the service looks for a network it waits on in vain.
const APPLE_START_TICK: Duration = Duration::from_secs(3);

/// Apple's container service as `container system status` finds it.
#[derive(Debug, PartialEq, Eq)]
pub enum AppleService {
    Running,
    Stopped,
    /// It gives no answer, as when it waits on a network that doesn't start: the ones
    /// launchd shows failing, maybe none.
    Stuck(Vec<String>),
}

/// The service as it answers: a wait named on the spinner while it is slow.
pub fn apple_service(rt: &Runtime) -> AppleService {
    crate::progress::wait("asking Apple's container service", || {
        apple_service_quietly(rt)
    })
}

/// [`apple_service`] printing nothing, for setup's look under its splash.
pub fn apple_service_quietly(rt: &Runtime) -> AppleService {
    match rt.run_limited(["system", "status"], APPLE_STATUS_LIMIT, 64 * 1024) {
        Ok(s) if apple_service_running(&s) => AppleService::Running,
        Err(e) if e.is::<crate::runtime::NoAnswer>() => AppleService::Stuck(failed_networks()),
        _ => AppleService::Stopped,
    }
}

/// Start the service; its first start downloads the kernel every container boots, which
/// `container` would otherwise ask about. The service starts every network it has before it
/// answers, and waits without end on one that doesn't start: one launchd shows failing on
/// two looks in a row ends the start. In `umpio setup`, which restarts such a service, the error
/// can't send the user to setup again.
pub fn start_apple_service(rt: &Runtime, in_setup: bool) -> Result<()> {
    let seen = Mutex::new(Vec::<String>::new());
    let stuck = Mutex::new(Vec::<String>::new());
    let stop = || {
        let now = failed_networks();
        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        let again: Vec<String> = now.iter().filter(|n| seen.contains(n)).cloned().collect();
        *seen = now;
        if again.is_empty() {
            return false;
        }
        *stuck.lock().unwrap_or_else(PoisonError::into_inner) = again;
        true
    };
    let status = crate::progress::step("starting the container service", || {
        crate::progress::tool_watched(
            rt,
            ["system", "start", "--enable-kernel-install"],
            (APPLE_START_TICK, &stop),
        )
    })?;
    let stuck = stuck.into_inner().unwrap_or_else(PoisonError::into_inner);
    if !stuck.is_empty() {
        return Err(if in_setup {
            anyhow!(
                "Apple's container service is stuck on network {}, which doesn't start when \
                 the service does; `umpio doctor --report` writes a report for an issue",
                quoted(&stuck)
            )
        } else {
            apple_stuck(&stuck)
        });
    }
    if !status.success() {
        bail!("`container system start --enable-kernel-install` failed");
    }
    Ok(())
}

/// Restart a service that doesn't answer. `container system stop` asks the service first,
/// so it hangs too: this unloads every launchd job of the service, as that command ends, and
/// starts it again. The containers it runs stop: `yes`, or a yes on the terminal, allows it.
pub fn restart_apple_service(rt: &Runtime, yes: bool) -> Result<()> {
    let ok = yes
        || crate::prompt::confirm(
            "Apple's container service isn't answering. Restart it? The containers it runs stop",
        );
    if !ok {
        return Err(crate::prompt::declined("restarted", "umpio setup --yes"));
    }
    crate::progress::step("stopping the container service", unload_apple_jobs)?;
    start_apple_service(rt, true)
}

/// What a command says of a service that doesn't answer: the networks it waits on, and how
/// to restart it.
pub fn apple_stuck(networks: &[String]) -> anyhow::Error {
    if networks.is_empty() {
        return anyhow!("Apple's container service isn't answering; `umpio setup` restarts it");
    }
    anyhow!(
        "Apple's container service is stuck on network {}, which doesn't start; \
         `umpio setup` restarts the service",
        quoted(networks)
    )
}

/// `names` each in backticks, joined by commas.
pub fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The labels of Apple's container service among launchd's jobs.
#[cfg(any(unix, test))]
const APPLE_JOBS: &str = "com.apple.container.";
/// A network's job: `<this><plugin>.<network>`.
const APPLE_NETWORK_JOBS: &str = "com.apple.container.container-network-";

/// What `launchctl list` prints: a job a line, its PID (`-` when not running), its last exit
/// status and its label. Empty where it can't run.
fn launchd_jobs() -> String {
    Command::new("launchctl")
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The networks of Apple's service whose job launchd shows failing: not running, its last
/// exit an error.
fn failed_networks() -> Vec<String> {
    parse_failed_networks(&launchd_jobs())
}

fn parse_failed_networks(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (pid, status, label) = (f.next()?, f.next()?, f.next()?);
            let (_plugin, network) = label.strip_prefix(APPLE_NETWORK_JOBS)?.split_once('.')?;
            (pid == "-" && status != "0" && !network.is_empty()).then(|| network.to_string())
        })
        .collect()
}

/// The labels of every launchd job of Apple's service in `list`.
#[cfg(any(unix, test))]
fn parse_apple_jobs(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| l.split_whitespace().nth(2))
        .filter(|label| label.starts_with(APPLE_JOBS))
        .map(str::to_string)
        .collect()
}

/// Unload every launchd job of Apple's service, in this user's GUI domain where `container`
/// registers them.
#[cfg(unix)]
fn unload_apple_jobs() -> Result<()> {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    for label in parse_apple_jobs(&launchd_jobs()) {
        // One that ended between the listing and here is gone already.
        let _ = Command::new("launchctl")
            .args(["bootout", &format!("gui/{uid}/{label}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let left = parse_apple_jobs(&launchd_jobs());
    if !left.is_empty() {
        bail!("launchd kept {}", quoted(&left));
    }
    Ok(())
}

#[cfg(not(unix))]
fn unload_apple_jobs() -> Result<()> {
    bail!("Apple's container runs only on macOS")
}

/// Whether `container system status` says the service runs.
fn apple_service_running(status: &str) -> bool {
    status.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some("status") && w.next() == Some("running")
    })
}

/// `container build`'s flags sizing its builder VM, which starts with 2 CPUs and 2 GB: too
/// small for this Rust workspace. `just images` computes the same.
pub fn apple_builder() -> [String; 4] {
    let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    let gib = host_memory_mib().map_or(8, |m| half_memory_mib(m) / 1024);
    [
        "--cpus".into(),
        cpus.to_string(),
        "--memory".into(),
        format!("{gib}g"),
    ]
}

/// The API socket podman forwards from the machine (macOS); None where it isn't a file.
pub fn api_socket() -> Option<std::path::PathBuf> {
    cfg!(target_os = "macos").then(|| {
        std::env::temp_dir()
            .join("podman")
            .join(format!("{}-api.sock", name()))
    })
}

/// What dev containers run on: `runsc` with the flags they need (see [`RUNSC_FLAGS`]).
/// Podman keeps a container's runtime path but not its flags, so a wrapper carries them to
/// every later call (start, exec, kill, delete).
pub fn runsc_path() -> String {
    format!(
        "{}/{}",
        gvisor_dir(GVISOR_RELEASE),
        shared::identity::RUNSC_WRAPPER
    )
}

/// Whether `runtime` is a runsc wrapper umpio wrote in its VM, of any release.
pub fn umpio_wrapper(runtime: &str) -> bool {
    let path = Path::new(runtime);
    path.file_name()
        .is_some_and(|n| n == shared::identity::RUNSC_WRAPPER)
        && (path.parent() == Some(Path::new(OLD_GVISOR_DIR)) || wrapper_release(runtime).is_some())
}

/// The gVisor release of umpio's wrapper at `runtime`, from its folder's name.
pub fn wrapper_release(runtime: &str) -> Option<&str> {
    let release = Path::new(runtime)
        .parent()?
        .to_str()?
        .strip_prefix(GVISOR_DIRS)?;
    (!release.is_empty() && !release.contains('/')).then_some(release)
}

/// Rootless runsc can't create cgroups; gVisor ignores setuid bits (sudo) unless allowed; its
/// root-filesystem overlay would drop writes (`sudo apt install …`) on every stop and leave a
/// backing file that blocks the next start, so the container keeps its own writable layer; and
/// its default dentry cache is too small for a repo's tree, which a mounted share's
/// `git status` would then walk anew each time. A tree of up to 100,000 files stays cached, at
/// about 3 to 5 KB of the sandbox's memory and a descriptor for each file it walked. The dev
/// end of the tun link connects to the gate's socket in the `link` volume, the one socket of
/// the machine's in its mounts.
pub const RUNSC_FLAGS: &str =
    "--ignore-cgroups --allow-suid --overlay2=none --dcache=100000 --host-uds=open";

/// What a dev container whose one link is its tun device adds: the sandbox's own network,
/// holding only its loopback. runsc copies no interface that is down from the container's
/// namespace, and podman's `--network none` leaves the loopback down there.
pub const RUNSC_LINK_FLAGS: &str = "--network=none";

/// What a Docker env's sandbox adds: raw sockets for dockerd, and packets it writes itself, for
/// the ARP Docker 28 and later sends on its bridges.
pub const RUNSC_DOCKER_FLAGS: &str = "--net-raw --allow-packet-socket-write";

/// umpio's runsc wrappers, side by side in one folder, each named for the dev containers it
/// runs. Podman keeps a container's runtime path, so a dev container an older umpio made keeps
/// running on the plain one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrapper {
    /// Dev containers an older umpio made, with a network card.
    Bridged,
    /// A dev container whose one link is its tun device.
    Link,
    /// A Docker env's dev container, on its tun link too.
    Docker,
}

impl Wrapper {
    pub const ALL: [Wrapper; 3] = [Wrapper::Bridged, Wrapper::Link, Wrapper::Docker];

    /// Where this wrapper is, beside umpio's wrapper `runtime` of any kind.
    pub fn at(self, runtime: &str) -> String {
        let suffix = match self {
            Wrapper::Bridged => "",
            Wrapper::Link => "-link",
            Wrapper::Docker => "-docker",
        };
        format!("{}{suffix}", plain_wrapper(runtime))
    }

    fn flags(self) -> String {
        match self {
            Wrapper::Bridged => RUNSC_FLAGS.into(),
            Wrapper::Link => format!("{RUNSC_FLAGS} {RUNSC_LINK_FLAGS}"),
            Wrapper::Docker => format!("{RUNSC_FLAGS} {RUNSC_LINK_FLAGS} {RUNSC_DOCKER_FLAGS}"),
        }
    }
}

/// The wrapper script of kind `wrapper` around the `runsc` at `runsc`.
pub fn runsc_wrapper(runsc: &str, wrapper: Wrapper) -> String {
    format!("#!/bin/sh\nexec {runsc} {} \"$@\"\n", wrapper.flags())
}

/// The plain wrapper beside `runtime`, umpio's wrapper of any kind.
fn plain_wrapper(runtime: &str) -> &str {
    ["-docker", "-link"]
        .iter()
        .find_map(|s| runtime.strip_suffix(s))
        .unwrap_or(runtime)
}

/// What a dev container made now runs on under gVisor, where config.toml's `gvisor` names
/// `gvisor`: the link wrapper beside umpio's own; a runsc of the user's as it is, with the
/// user's flags.
pub fn link_runtime(paths: &crate::paths::Paths, gvisor: &str) -> String {
    let local = paths.data.join(shared::identity::RUNSC_WRAPPER);
    if umpio_wrapper(gvisor) || Path::new(gvisor) == local {
        Wrapper::Link.at(gvisor)
    } else {
        gvisor.into()
    }
}

/// Where the flags the runsc wrappers were last written with are kept.
fn wrapper_flags(paths: &crate::paths::Paths) -> PathBuf {
    paths.data.join("runsc-flags")
}

/// What [`wrapper_flags`] holds once every wrapper carries today's flags.
fn flags_record() -> String {
    Wrapper::ALL.map(Wrapper::flags).join("\n")
}

/// Record that the runsc wrappers now carry today's flags.
pub fn wrapper_written(paths: &crate::paths::Paths) -> Result<()> {
    std::fs::create_dir_all(&paths.data)?;
    std::fs::write(wrapper_flags(paths), flags_record())?;
    Ok(())
}

/// Write every runsc wrapper beside `runtime` again where they are umpio's own (in umpio's VM,
/// or setup's in this machine's data folder) and an older umpio wrote them: podman keeps a
/// container's runtime path, so the next start of a gVisor container takes the flags. A call
/// into the VM once per change of the flags.
pub fn current_wrapper(paths: &crate::paths::Paths, rt: &Runtime, runtime: &str) -> Result<()> {
    if std::fs::read_to_string(wrapper_flags(paths)).is_ok_and(|f| f == flags_record()) {
        return Ok(());
    }
    let runtime = plain_wrapper(runtime);
    let local = paths.data.join(shared::identity::RUNSC_WRAPPER);
    if is_umpio(rt.connection.as_deref()) && umpio_wrapper(runtime) {
        write_wrapper(&rt.bin, runtime)?;
    } else if Path::new(runtime) == local {
        let script = std::fs::read_to_string(&local)?;
        if let Some(runsc) = runsc_of(&script) {
            local_wrappers(&local, runsc)?;
        }
    } else {
        return Ok(());
    }
    wrapper_written(paths)
}

/// The `runsc` a wrapper `script` runs.
fn runsc_of(script: &str) -> Option<&str> {
    script
        .lines()
        .find_map(|l| l.strip_prefix("exec "))?
        .split(' ')
        .next()
}

/// The gVisor release of the runsc umpio's wrapper on this machine at `wrapper` runs, as
/// `runsc --version` says it (`runsc version release-20261229.0`).
pub fn local_release(wrapper: &Path) -> Option<String> {
    let script = std::fs::read_to_string(wrapper).ok()?;
    let out = std::process::Command::new(runsc_of(&script)?)
        .arg("--version")
        .output()
        .ok()?;
    release_of(&String::from_utf8_lossy(&out.stdout))
}

/// The release `runsc --version` printed `version` names.
fn release_of(version: &str) -> Option<String> {
    let release = version
        .split_whitespace()
        .find_map(|w| w.strip_prefix("release-"))?;
    (!release.is_empty()).then(|| release.to_string())
}

/// Write umpio's wrappers on this machine beside the plain one at `plain`, around the `runsc`
/// at `runsc`, where they differ.
pub fn local_wrappers(plain: &Path, runsc: &str) -> Result<()> {
    for wrapper in Wrapper::ALL {
        let at = PathBuf::from(wrapper.at(&plain.display().to_string()));
        let want = runsc_wrapper(runsc, wrapper);
        if std::fs::read_to_string(&at).ok().as_deref() != Some(want.as_str()) {
            write_local(&at, &want)?;
        }
    }
    Ok(())
}

/// Write a wrapper on this machine, runnable.
fn write_local(at: &Path, script: &str) -> Result<()> {
    std::fs::write(at, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Intermediate ID where the dev container of env `octet` starts its user namespace: each env
/// gets its own range, and none maps to the machine user that owns podman.
pub fn dev_id_start(octet: u8) -> u32 {
    1 + u32::from(octet) * ID_RANGE
}

/// Podman's machines and whether each runs; `None` when podman couldn't list them.
fn machines(bin: &str) -> Option<Vec<(String, bool)>> {
    let out = Command::new(bin)
        .args(["machine", "ls", "--format", "json"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    parse_machines(&out.stdout)
}

fn parse_machines(json: &[u8]) -> Option<Vec<(String, bool)>> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let machines = v
        .as_array()?
        .iter()
        .filter_map(|m| {
            let name = m.get("Name")?.as_str()?.trim_end_matches('*').to_string();
            let running = m.get("Running").and_then(Value::as_bool).unwrap_or(false);
            Some((name, running))
        })
        .collect();
    Some(machines)
}

/// The host's RAM, to size the VM (macOS and Windows; elsewhere no VM is created).
pub fn host_memory_mib() -> Option<u64> {
    let out = if cfg!(target_os = "macos") {
        Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?
    } else if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory",
            ])
            .output()
            .ok()?
    } else {
        return None;
    };
    let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some(bytes / (1024 * 1024))
}

/// What umpio's VM and Apple's image builder get of a host's `mib`: half, 4 to 16 GiB.
pub fn half_memory_mib(mib: u64) -> u64 {
    (mib / 2).clamp(4096, 16_384)
}

pub fn exists(bin: &str) -> bool {
    machines(bin).is_some_and(|all| all.iter().any(|(n, _)| n == name()))
}

pub fn running(bin: &str) -> bool {
    machines(bin).is_some_and(|all| all.iter().any(|(n, r)| n == name() && *r))
}

/// Run `c`, a `podman machine` command: what it prints stays off the terminal, but for its
/// last lines when it fails (`o` and `--verbose` show it as it comes).
fn run(c: Command, what: &str) -> Result<()> {
    if !crate::progress::host(c)?.success() {
        bail!("{what} failed");
    }
    Ok(())
}

/// `podman machine` with the company proxy envs go through, if any, as its proxy variables:
/// it downloads the VM's image through them and, as the VM starts, copies them into it for its
/// pulls (and removes what an earlier start copied when there are none). Without a company
/// proxy, the variables umpio was started with stay as they are.
fn machine_command(bin: &str) -> Command {
    machine_command_through(bin, crate::proxy::configured().as_ref())
}

fn machine_command_through(bin: &str, route: Option<&shared::proxy::UpstreamProxy>) -> Command {
    let mut c = Command::new(bin);
    if let Some(route) = route {
        c.envs(crate::proxy::runtime_vars(route));
    }
    c
}

/// Create the machine with no host folders mounted.
pub fn create(bin: &str, cpus: u32, memory_mib: u64) -> Result<()> {
    let mut c = machine_command(bin);
    c.args(["machine", "init", NAME, "--volume", ""]).args([
        "--cpus",
        &cpus.to_string(),
        "--memory",
        &memory_mib.to_string(),
    ]);
    crate::progress::step(
        &format!("creating umpio's VM `{NAME}` ({cpus} CPUs, {memory_mib} MiB, no host folders)"),
        || run(c, "podman machine init"),
    )?;
    MADE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Start umpio's machine. Podman runs one machine at a time, so another running one is
/// stopped first: `yes`, or a yes on the terminal, allows that.
pub fn start(bin: &str, yes: bool) -> Result<()> {
    let all = machines(bin);
    if all
        .as_ref()
        .is_some_and(|all| !all.iter().any(|(n, _)| n == name()))
    {
        bail!(
            "umpio's VM `{}` is gone: `umpio setup` creates it again",
            name()
        );
    }
    let all = all.unwrap_or_default();
    if all.iter().any(|(n, r)| n == name() && *r) {
        return Ok(());
    }
    if let Some((other, _)) = all.into_iter().find(|(n, r)| *r && n != name()) {
        let ok = yes
            || crate::prompt::confirm(&format!(
                "umpio's VM is stopped and podman runs one machine at a time. Stop `{other}` and start `{}`?",
                name()
            ));
        if !ok {
            bail!(
                "umpio's VM is stopped while `{other}` runs; `podman machine stop {other}`, then try again"
            );
        }
        let mut c = Command::new(bin);
        c.args(["machine", "stop", &other]);
        crate::progress::step(&format!("stopping `{other}`"), || {
            run(c, "podman machine stop")
        })?;
    }
    let mut c = machine_command(bin);
    c.args(["machine", "start", name()]);
    crate::progress::step("starting umpio's VM", || run(c, "podman machine start"))
}

pub fn stop(bin: &str) -> Result<()> {
    let mut c = Command::new(bin);
    c.args(["machine", "stop", name()]);
    crate::progress::wait("stopping umpio's VM", || run(c, "podman machine stop"))
}

/// Delete the machine with everything in it, and its podman connections.
pub fn remove(bin: &str) -> Result<()> {
    let mut c = Command::new(bin);
    c.args(["machine", "rm", "-f", name()]);
    crate::progress::wait("removing umpio's VM", || run(c, "podman machine rm"))
}

/// The machine's state and size in a line, from `podman machine inspect`.
pub fn info(bin: &str) -> Option<String> {
    let out = Command::new(bin)
        .args(["machine", "inspect", name()])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    describe(&serde_json::from_slice(&out.stdout).ok()?)
}

fn describe(v: &Value) -> Option<String> {
    let m = v.as_array()?.first()?;
    let r = &m["Resources"];
    let n = |v: &Value| v.as_u64().map_or_else(|| "?".into(), |n| n.to_string());
    Some(format!(
        "{}, {} CPUs, {} MiB memory, {} GiB disk, {}",
        m["State"].as_str().unwrap_or("?"),
        n(&r["CPUs"]),
        n(&r["Memory"]),
        n(&r["DiskSize"]),
        if m["Rootful"].as_bool() == Some(true) {
            "rootful"
        } else {
            "rootless"
        }
    ))
}

/// The machine's disk file and the bytes it takes on this machine's disk: a sparse file takes
/// what was written to it and not trimmed since, however little the VM still uses. None where
/// podman's config for the machine doesn't name the file, or off unix (Windows' WSL and
/// Hyper-V disks are no sparse files).
pub fn disk_file(bin: &str) -> Option<(PathBuf, u64)> {
    let out = Command::new(bin)
        .args(["machine", "inspect", name()])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let dir = v.as_array()?.first()?["ConfigDir"]["Path"].as_str()?;
    let config = std::fs::read(Path::new(dir).join(format!("{}.json", name()))).ok()?;
    let path = PathBuf::from(image_path(&serde_json::from_slice(&config).ok()?)?);
    allocated(&path).map(|n| (path, n))
}

/// The disk image in podman's config for a machine (`<config dir>/<name>.json`).
fn image_path(config: &Value) -> Option<&str> {
    config["ImagePath"]["Path"].as_str()
}

#[cfg(unix)]
fn allocated(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| m.blocks() * 512)
}

#[cfg(not(unix))]
fn allocated(_: &Path) -> Option<u64> {
    None
}

/// Tell the VM's disk which blocks its filesystems no longer use, so the disk file on this
/// machine can shrink: without it the file keeps every block ever written to it.
pub fn trim(bin: &str) -> Result<()> {
    ssh(bin, "sudo fstrim -a")
        .map(drop)
        .context("trim umpio's VM disk")
}

/// Run a shell command inside the machine as its user; returns stdout.
pub fn ssh(bin: &str, script: &str) -> Result<String> {
    let out = Command::new(bin)
        .args(["machine", "ssh", name(), script])
        .stdin(Stdio::null())
        .output()
        .context("podman machine ssh")?;
    if !out.status.success() {
        bail!(
            "in umpio's VM: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What WSL gives every distro unless its `/etc/wsl.conf` says otherwise: the drives
/// (`/mnt/c`), fstab's mounts, Windows programs and the GPU's drivers. Off, each, in umpio's VM.
const WSL_SEALED: [(&str, &[&str]); 3] = [
    ("automount", &["enabled = false", "mountFsTab = false"]),
    ("interop", &["enabled = false", "appendWindowsPath = false"]),
    ("gpu", &["enabled = false"]),
];

/// `current`, an `/etc/wsl.conf`, with [`WSL_SEALED`]'s sections in place of its own.
fn wsl_sealed(current: &str) -> String {
    let mut kept = String::new();
    let mut ours = false;
    for line in current.lines() {
        if let Some(section) = line
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        {
            let section = section.trim().to_ascii_lowercase();
            ours = WSL_SEALED.iter().any(|(s, _)| *s == section);
        }
        if !ours {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    let mut out = kept.trim_end().to_string();
    for (section, keys) in WSL_SEALED {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("[{section}]"));
        for key in keys {
            out.push('\n');
            out.push_str(key);
        }
    }
    out.push('\n');
    out
}

/// Under WSL, turn off what WSL shares with umpio's VM ([`WSL_SEALED`]), and restart it where
/// that changed anything: WSL reads `/etc/wsl.conf` as the distro starts.
pub fn seal_wsl(bin: &str) -> Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let out = ssh(
        bin,
        "grep -qi microsoft /proc/sys/kernel/osrelease || exit 0; \
         echo wsl; cat /etc/wsl.conf 2>/dev/null || true",
    )
    .context("read umpio's VM's WSL settings")?;
    let Some(current) = out.strip_prefix("wsl\n") else {
        return Ok(());
    };
    let sealed = wsl_sealed(current);
    if sealed == current {
        return Ok(());
    }
    crate::progress::step(
        "turning off WSL's drives, Windows programs and GPU in umpio's VM",
        || {
            ssh(
                bin,
                &format!(
                    "printf %s {} | sudo tee /etc/wsl.conf >/dev/null",
                    crate::text::sh_quote(&sealed)
                ),
            )
            .context("write umpio's VM's WSL settings")?;
            let mut c = Command::new(bin);
            c.args(["machine", "stop", name()]);
            run(c, "podman machine stop")?;
            // WSL ends a distro after its stop returns: a start before that is refused.
            for _ in 0..60 {
                if !running(bin) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            let mut c = machine_command(bin);
            c.args(["machine", "start", name()]);
            run(c, "podman machine start")
        },
    )
}

/// Give the machine's user `count` subordinate IDs. The migrate takes the new IDs into a new
/// user namespace, which the API service has to join: a service already running (`machine
/// start` started it) keeps the old one, where the mounts of containers made over `ssh`
/// (every gVisor env's) aren't seen, so each `exec` into them fails.
fn subordinate_ids_script(count: u32) -> String {
    format!(
        "set -e; u=$(id -un); want=\"$u:100000:{count}\"; \
         if [ \"$(cat /etc/subuid)\" != \"$want\" ] || [ \"$(cat /etc/subgid)\" != \"$want\" ]; then \
           echo \"$want\" | sudo tee /etc/subuid /etc/subgid >/dev/null; podman system migrate; \
           systemctl --user try-restart podman.service 2>/dev/null || true; \
         fi"
    )
}

/// Give the machine's user enough subordinate IDs for a range per env, and install gVisor.
pub fn prepare(bin: &str) -> Result<()> {
    ssh(bin, &subordinate_ids_script(ID_RANGE * ID_RANGES)).context("configure subordinate IDs")?;
    let dir = gvisor_dir(GVISOR_RELEASE);
    let have =
        ssh(bin, &format!("{dir}/runsc --version 2>/dev/null | head -1")).unwrap_or_default();
    if have.contains(&format!("release-{GVISOR_RELEASE}")) {
        return write_wrapper(bin, &runsc_path());
    }
    crate::progress::step(
        &format!("installing gVisor {GVISOR_RELEASE} in umpio's VM"),
        || {
            ssh(
                bin,
                &format!(
                    // The proxy variables the VM's start copied in, if any.
                    "if [ -r {PROXY_ENV} ]; then . {PROXY_ENV}; fi; \
                     set -e; d=$(mktemp -d); cd \"$d\"; \
                     u=https://storage.googleapis.com/gvisor/releases/release/{GVISOR_RELEASE}/$(uname -m); \
                     curl -fsSLO \"$u/gvisor.tar.bz2\"; curl -fsSLO \"$u/gvisor.tar.bz2.sha512\"; \
                     sha512sum -c gvisor.tar.bz2.sha512 >/dev/null; \
                     sudo rm -rf {dir}; sudo mkdir -p {dir}; \
                     sudo tar xjf gvisor.tar.bz2 -C {dir}; cd /; rm -rf \"$d\""
                ),
            )
        },
    )
    .context("install gVisor")?;
    write_wrapper(bin, &runsc_path())
}

/// Write umpio's wrappers beside the plain one at `wrapper`, around the `runsc` in their
/// folder.
fn write_wrapper(bin: &str, wrapper: &str) -> Result<()> {
    let dir = Path::new(wrapper)
        .parent()
        .and_then(Path::to_str)
        .unwrap_or_default();
    let runsc = format!("{dir}/runsc");
    let writes = Wrapper::ALL.map(|w| {
        format!(
            "printf %s {} | sudo tee {} >/dev/null",
            crate::text::sh_quote(&runsc_wrapper(&runsc, w)),
            w.at(wrapper)
        )
    });
    let all = Wrapper::ALL.map(|w| w.at(wrapper)).join(" ");
    ssh(
        bin,
        &format!("{} && sudo chmod 755 {all}", writes.join(" && ")),
    )
    .context("install the runsc wrappers")?;
    Ok(())
}

/// What the tun link needs in umpio's VM that SELinux doesn't allow: a crun container
/// (`container_t`: the gate, a dev container with `isolation = "container"`) opening the tun
/// device, which only containers given the device have; and a Docker env's dev container under
/// crun (`container_engine_t`) connecting to its gate's socket, the one socket in its mounts. A
/// policy module of umpio's, in CIL, which `semodule` takes as text.
pub const TUN_POLICY: &str = "\
(allow container_t tun_tap_device_t (chr_file (getattr open read write ioctl)))
(allow container_engine_t container_t (unix_stream_socket (connectto)))";
const TUN_MODULE: &str = "umpio_tun";

/// Where the policy umpio's VM was last given is kept.
fn policy_record(paths: &crate::paths::Paths) -> PathBuf {
    paths.data.join("vm-policy")
}

/// Install [`TUN_POLICY`] in umpio's VM where this umpio hasn't yet, or with `again` (a new
/// VM): a call into the VM once per change of the policy. A VM without SELinux (WSL's) takes
/// none: WSL's kernel has the `/sys/fs/selinux` folder with SELinux off, so only a mounted
/// selinuxfs (its `enforce`) says it is on.
pub fn current_policy(paths: &crate::paths::Paths, bin: &str, again: bool) -> Result<()> {
    let record = policy_record(paths);
    if !again && std::fs::read_to_string(&record).is_ok_and(|p| p == TUN_POLICY) {
        return Ok(());
    }
    crate::progress::wait("allowing the tun device in umpio's VM", || {
        ssh(
            bin,
            &format!(
                "[ -e /sys/fs/selinux/enforce ] || exit 0; d=$(mktemp -d); \
                 printf '%s\\n' {} >\"$d/{TUN_MODULE}.cil\" && sudo semodule -i \"$d/{TUN_MODULE}.cil\"; \
                 r=$?; rm -rf \"$d\"; exit $r",
                crate::text::sh_quote(TUN_POLICY)
            ),
        )
        .context("install umpio's SELinux module for the tun device")
    })?;
    std::fs::create_dir_all(&paths.data)?;
    std::fs::write(record, TUN_POLICY)?;
    Ok(())
}

/// Host folders mounted into the machine, but luoto 0.7's read-only shares folder.
pub fn host_mounts(bin: &str) -> Result<Vec<String>> {
    let out = ssh(bin, "findmnt -rn -o TARGET,FSTYPE,OPTIONS")?;
    Ok(foreign_mounts(&out))
}

/// The host folders among `findmnt -rn -o TARGET,FSTYPE,OPTIONS` lines, but luoto 0.7's
/// shares folder mounted read-only.
fn foreign_mounts(findmnt: &str) -> Vec<String> {
    findmnt
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((f.next()?, f.next()?, f.next().unwrap_or("")))
        })
        .filter(|(_, fs, _)| {
            matches!(*fs, "virtiofs" | "9p" | "v9fs" | "drvfs") || fs.starts_with("fuse.sshfs")
        })
        .filter(|(t, _, opts)| !(*t == SHARES_IN_VM && opts.split(',').any(|o| o == "ro")))
        .map(|(t, _, _)| t.to_string())
        .collect()
}

/// The folder luoto 0.7 and older attached to the machine, read-only, for shares' clones: a
/// machine that has it keeps it (podman adds no folder to a machine later, nor removes one),
/// and nothing uses it now. Its tag and where it is inside.
pub const SHARES_TAG: &str = "luoto-shares";
pub const SHARES_IN_VM: &str = "/var/mnt/luoto-shares";

/// The machine's config file, which podman reads at every start.
fn config_file(bin: &str) -> Option<PathBuf> {
    let out = Command::new(bin)
        .args(["machine", "inspect", name()])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let dir = PathBuf::from(v.as_array()?.first()?["ConfigDir"]["Path"].as_str()?);
    let file = format!("{}.json", name());
    std::iter::once(dir.join(&file))
        .chain(
            std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().join(&file)),
        )
        .find(|p| p.is_file())
}

/// Whether the machine's config attaches luoto 0.7's shares folder.
pub fn has_shares(bin: &str) -> bool {
    config_file(bin)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| shares_entry(&v).is_some())
}

fn shares_entry(config: &Value) -> Option<&Value> {
    config["Mounts"]
        .as_array()?
        .iter()
        .find(|m| m["Tag"] == SHARES_TAG)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_runsc_release_is_read_from_its_version() {
        let v = "runsc version release-20261229.0\nspec: 1.2.0\n";
        assert_eq!(super::release_of(v).as_deref(), Some("20261229.0"));
        assert_eq!(super::release_of("runsc version 0.0.0\n"), None);
        assert_eq!(super::release_of("release-"), None);
    }

    /// What `subordinate_ids_script` runs in a VM whose `/etc/subuid` reads `current`, with
    /// stand-ins for the commands it calls.
    #[cfg(unix)]
    fn ids_script_runs(current: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let log = d.join("log");
        for (name, body) in [
            ("id", "echo core".to_string()),
            ("cat", format!("echo '{current}'")),
            (
                "sudo",
                "echo \"sudo $*\" >> \"$LOG\"; while read -r _; do :; done".into(),
            ),
            ("podman", "echo \"podman $*\" >> \"$LOG\"".into()),
            ("systemctl", "echo \"systemctl $*\" >> \"$LOG\"".into()),
        ] {
            let bin = d.join(name);
            std::fs::write(&bin, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &super::subordinate_ids_script(65_536)])
            .env("PATH", d)
            .env("LOG", &log)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        std::fs::read_to_string(&log).unwrap_or_default()
    }

    #[cfg(unix)]
    #[test]
    fn new_subordinate_ids_restart_the_api_service_into_their_namespace() {
        assert_eq!(
            ids_script_runs("core:100000:1000000"),
            "sudo tee /etc/subuid /etc/subgid\npodman system migrate\n\
             systemctl --user try-restart podman.service\n"
        );
        assert_eq!(ids_script_runs("core:100000:65536"), "");
    }

    #[test]
    fn umpio_knows_its_runsc_wrappers_of_every_release() {
        let current = super::runsc_path();
        assert_eq!(
            super::wrapper_release(&current),
            Some(super::GVISOR_RELEASE)
        );
        assert!(super::umpio_wrapper(&current));
        let old = "/usr/local/lib/gvisor/umpio-runsc";
        assert!(super::umpio_wrapper(old));
        assert_eq!(super::wrapper_release(old), None);
        let other = "/usr/local/lib/gvisor-20261019.0/umpio-runsc";
        assert_eq!(super::wrapper_release(other), Some("20261019.0"));
        for theirs in [
            "/usr/bin/runsc",
            "/usr/local/lib/gvisor-20261019.0/runsc",
            "/usr/local/lib/gvisor-/umpio-runsc",
            "/usr/local/lib/gvisor-x/y/umpio-runsc",
        ] {
            assert!(!super::umpio_wrapper(theirs), "{theirs}");
        }
    }

    #[test]
    fn umpios_vm_downloads_and_starts_with_the_company_proxy_envs_go_through() {
        use std::ffi::OsStr;
        let route = shared::proxy::UpstreamProxy {
            host: shared::THIS_MACHINE.into(),
            port: 3128,
            ..Default::default()
        };
        let c = super::machine_command_through("podman", Some(&route));
        let env: Vec<_> = c.get_envs().collect();
        // Windows' variable names ignore case: `https_proxy` is `HTTPS_PROXY` there.
        let vars: &[&str] = if cfg!(windows) {
            &["HTTP_PROXY", "HTTPS_PROXY"]
        } else {
            &["HTTP_PROXY", "HTTPS_PROXY", "https_proxy"]
        };
        for var in vars {
            assert!(
                env.contains(&(OsStr::new(var), Some(OsStr::new("http://localhost:3128")))),
                "{var}: {env:?}"
            );
        }
        assert_eq!(
            super::machine_command_through("podman", None)
                .get_envs()
                .count(),
            0
        );
    }

    #[test]
    fn each_wrapper_carries_the_flags_of_the_dev_containers_it_runs() {
        use super::{RUNSC_DOCKER_FLAGS, RUNSC_LINK_FLAGS, Wrapper, runsc_wrapper};
        let old = "#!/bin/sh\nexec /usr/bin/runsc --ignore-cgroups --allow-suid \
                   --overlay2=none \"$@\"\n";
        assert_eq!(super::runsc_of(old), Some("/usr/bin/runsc"));
        assert_eq!(super::runsc_of("#!/bin/sh\necho mine\n"), None);
        let has = |w, flags| runsc_wrapper("/r", w).contains(flags);
        // A dev container with a network card keeps it; one on its tun link has a loopback.
        assert!(!has(Wrapper::Bridged, RUNSC_LINK_FLAGS));
        assert!(has(Wrapper::Link, RUNSC_LINK_FLAGS) && !has(Wrapper::Link, "--net-raw"));
        assert!(has(Wrapper::Docker, RUNSC_LINK_FLAGS) && has(Wrapper::Docker, RUNSC_DOCKER_FLAGS));
        let plain = super::runsc_path();
        for w in Wrapper::ALL {
            for from in Wrapper::ALL {
                assert_eq!(w.at(&from.at(&plain)), w.at(&plain));
            }
        }
        assert_eq!(Wrapper::Bridged.at(&plain), plain);
        assert_eq!(Wrapper::Link.at(&plain), format!("{plain}-link"));
    }

    #[test]
    fn a_dev_container_runs_on_umpios_link_wrapper_or_the_users_own_runsc() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::paths::Paths {
            config: tmp.path().join("config"),
            data: tmp.path().join("data"),
        };
        let local = paths.data.join(shared::identity::RUNSC_WRAPPER);
        let local = local.to_str().unwrap();
        for ours in [
            &super::runsc_path(),
            "/usr/local/lib/gvisor/umpio-runsc",
            local,
        ] {
            assert_eq!(super::link_runtime(&paths, ours), format!("{ours}-link"));
        }
        assert_eq!(
            super::link_runtime(&paths, "/usr/bin/runsc"),
            "/usr/bin/runsc"
        );
    }

    #[test]
    fn a_wrapper_setup_wrote_here_is_rewritten_once_and_the_users_own_runsc_never() {
        use crate::paths::Paths;
        use crate::runtime::{Flavor, Runtime};
        let tmp = tempfile::tempdir().unwrap();
        let paths = |name: &str| Paths {
            config: tmp.path().join(name).join("config"),
            data: tmp.path().join(name).join("data"),
        };
        let local = Runtime {
            bin: "podman".into(),
            flavor: Flavor::Podman,
            connection: None,
            api: None,
        };
        let old = "#!/bin/sh\nexec /usr/bin/runsc --ignore-cgroups --allow-suid \
                   --overlay2=none \"$@\"\n";
        let ours = paths("ours");
        std::fs::create_dir_all(&ours.data).unwrap();
        let wrapper = ours.data.join(shared::identity::RUNSC_WRAPPER);
        std::fs::write(&wrapper, old).unwrap();
        let at = wrapper.to_str().unwrap();
        super::current_wrapper(&ours, &local, at).unwrap();
        // Every kind, beside it, around the same runsc.
        for w in super::Wrapper::ALL {
            assert_eq!(
                std::fs::read_to_string(w.at(at)).unwrap(),
                super::runsc_wrapper("/usr/bin/runsc", w)
            );
        }
        assert_eq!(
            std::fs::read_to_string(super::wrapper_flags(&ours)).unwrap(),
            super::flags_record()
        );
        // Once its flags are recorded, the wrapper isn't read again.
        std::fs::write(&wrapper, old).unwrap();
        super::current_wrapper(&ours, &local, at).unwrap();
        assert_eq!(std::fs::read_to_string(&wrapper).unwrap(), old);

        let theirs = paths("theirs");
        let runsc = tmp.path().join("runsc");
        std::fs::write(&runsc, old).unwrap();
        for at in [runsc.to_str().unwrap(), &super::runsc_path()] {
            super::current_wrapper(&theirs, &local, at).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&runsc).unwrap(), old);
        assert!(!theirs.data.exists());
    }

    #[test]
    fn the_vm_gets_half_the_hosts_memory_from_4_to_16_gib() {
        let gib = |host: u64| super::half_memory_mib(host * 1024) / 1024;
        assert_eq!(gib(6), 4);
        assert_eq!(gib(8), 4);
        assert_eq!(gib(16), 8);
        assert_eq!(gib(24), 12);
        assert_eq!(gib(64), 16);
    }

    #[test]
    fn apple_needs_macos_26() {
        assert_eq!(super::macos_major("26.0"), Some(26));
        assert_eq!(super::macos_major("15.6.1\n"), Some(15));
        assert_eq!(super::macos_major(""), None);
        let status = "FIELD   VALUE\nstatus  running\nclient.version  1.7.1\n";
        assert!(super::apple_service_running(status));
        assert!(!super::apple_service_running("status  stopped\n"));
    }

    /// `launchctl list` while Apple's service waited on a network vmnet refused to create.
    const STUCK_JOBS: &str = "PID\tStatus\tLabel\n\
        79146\t0\tcom.apple.container.container-network-vmnet.default\n\
        -\t0\tcom.apple.container.container-core-images\n\
        79134\t0\tcom.apple.container.apiserver\n\
        687\t0\tcom.apple.containermanagerd\n\
        -\t1\tcom.apple.container.container-network-vmnet.umpio-dev-vault-out\n\
        -\t0\tcom.apple.ContainerMigrationService\n";

    #[test]
    fn a_network_launchd_shows_failing_is_the_one_the_service_waits_on() {
        assert_eq!(
            super::parse_failed_networks(STUCK_JOBS),
            ["umpio-dev-vault-out"]
        );
        // Respawned, or exited cleanly: not failing.
        let running = STUCK_JOBS.replace("-\t1\t", "80510\t1\t");
        assert!(super::parse_failed_networks(&running).is_empty());
        let clean = STUCK_JOBS.replace("-\t1\t", "-\t0\t");
        assert!(super::parse_failed_networks(&clean).is_empty());
        // Killed by a signal.
        let killed = STUCK_JOBS.replace("-\t1\t", "-\t-9\t");
        assert_eq!(
            super::parse_failed_networks(&killed),
            ["umpio-dev-vault-out"]
        );
        assert!(super::parse_failed_networks("").is_empty());
    }

    #[test]
    fn a_restart_unloads_only_the_services_own_jobs() {
        assert_eq!(
            super::parse_apple_jobs(STUCK_JOBS),
            [
                "com.apple.container.container-network-vmnet.default",
                "com.apple.container.container-core-images",
                "com.apple.container.apiserver",
                "com.apple.container.container-network-vmnet.umpio-dev-vault-out",
            ]
        );
    }

    #[test]
    fn a_listing_podman_could_not_give_names_no_machine_gone() {
        let listed = br#"[{"Name": "umpio*", "Running": true}, {"Name": "other"}]"#;
        assert_eq!(
            super::parse_machines(listed).unwrap(),
            [("umpio".to_string(), true), ("other".to_string(), false)]
        );
        assert_eq!(super::parse_machines(b"[]").unwrap(), []);
        assert!(super::parse_machines(b"").is_none());
        assert!(super::parse_machines(b"Error: cannot connect").is_none());
    }

    #[test]
    fn wsl_keeps_podmans_settings_and_gives_umpios_vm_none_of_windows() {
        let podman = "[user]\ndefault=user\n\n[automount]\noptions = \"metadata\"\n\
                      [Interop]\nenabled=true\n[boot]\nsystemd=true\n";
        let sealed = super::wsl_sealed(podman);
        assert_eq!(
            sealed,
            "[user]\ndefault=user\n\n[boot]\nsystemd=true\n\n\
             [automount]\nenabled = false\nmountFsTab = false\n\n\
             [interop]\nenabled = false\nappendWindowsPath = false\n\n\
             [gpu]\nenabled = false\n"
        );
        // Sealed once, it stays as it is: no restart on the next `setup`.
        assert_eq!(super::wsl_sealed(&sealed), sealed);
        assert!(super::wsl_sealed("").starts_with("[automount]\n"));
    }

    #[test]
    fn only_the_read_only_shares_folder_may_be_mounted() {
        let ro = format!("{} virtiofs ro,nosuid,nodev,noexec", super::SHARES_IN_VM);
        let rw = format!("{} virtiofs rw,nosuid", super::SHARES_IN_VM);
        let other = "/Users virtiofs ro";
        assert!(super::foreign_mounts(&format!("/ xfs rw\n{ro}")).is_empty());
        assert_eq!(super::foreign_mounts(&rw), [super::SHARES_IN_VM]);
        assert_eq!(super::foreign_mounts(other), ["/Users"]);
    }

    #[test]
    fn describes_the_machine_in_a_line_without_its_paths() {
        let v = serde_json::json!([{
            "Name": "umpio", "State": "running", "Rootful": false,
            "Resources": {"CPUs": 6, "Memory": 8192, "DiskSize": 100},
            "ConfigDir": {"Path": "/Users/someone/.config/containers/podman/machine"}
        }]);
        assert_eq!(
            super::describe(&v).unwrap(),
            "running, 6 CPUs, 8192 MiB memory, 100 GiB disk, rootless"
        );
        assert!(super::describe(&serde_json::json!([])).is_none());
    }

    #[test]
    fn the_disk_image_comes_from_podmans_machine_config() {
        // `<config dir>/umpio.json` as podman 5 writes it (trimmed).
        let config = serde_json::json!({
            "ConfigPath": {"Path": "/Users/someone/.config/containers/podman/machine/applehv/umpio.json"},
            "Created": "2026-10-01T09:12:40.123456+03:00",
            "ImagePath": {"Path": "/Users/someone/.local/share/containers/podman/machine/applehv/umpio-arm64.raw"},
            "Name": "umpio",
            "Resources": {"CPUs": 6, "DiskSize": 100, "Memory": 8192, "USBs": []},
            "AppleHypervisor": {"Vfkit": {"Endpoint": "http://localhost:51244"}}
        });
        assert_eq!(
            super::image_path(&config),
            Some("/Users/someone/.local/share/containers/podman/machine/applehv/umpio-arm64.raw")
        );
        assert_eq!(
            super::image_path(&serde_json::json!({"Name": "umpio"})),
            None
        );
    }
}
