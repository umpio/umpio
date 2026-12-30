//! Docker inside an env end to end, against the container runtime this build's instance uses
//! (`umpio-dev`), with its images built (`just images`): `just e2e`. It makes one env there,
//! `e2e-docker-<pid>`, and removes it again. Where Docker can't run inside an env (Docker
//! without Sysbox), it checks that the CLI refuses instead.
//!
//! What only a real env shows: the daemon starting at the first `docker` command, a published
//! port on the env's localhost, an inner container's HTTPS through the gate with the env's CA
//! and its denial of a host the env doesn't allow, an image for another platform refused in
//! one line, and images kept across `up --recreate`.

#![cfg(unix)]

use std::process::{Command, Output, Stdio};

const UMPIO: &str = env!("CARGO_BIN_EXE_umpio");

fn umpio(args: &[&str]) -> Output {
    Command::new(UMPIO)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// stdout and stderr of a run that must have exited with `code`.
fn said(args: &[&str], code: i32) -> String {
    let out = umpio(args);
    assert_eq!(
        out.status.code(),
        Some(code),
        "umpio {args:?}:\n{}",
        text(&out)
    );
    text(&out)
}

/// What `script` prints in `env` as its user, stdout and stderr, however it exits.
fn peek(env: &str, script: &str) -> String {
    text(&umpio(&["shell", "-e", env, "--", "sh", "-c", script]))
        .trim()
        .to_string()
}

/// Removes the env however the test ends.
struct Cleanup(String);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = umpio(&["rm", "-e", &self.0, "--yes"]);
    }
}

/// A platform the env doesn't run: the other of the two umpio's VMs come in.
const FOREIGN: &str = if cfg!(target_arch = "aarch64") {
    "linux/amd64"
} else {
    "linux/arm64"
};

#[test]
#[ignore = "needs a container runtime and umpio's images; run with `just e2e`"]
fn an_env_runs_its_own_docker_behind_its_gate() {
    let c = Cleanup(format!("e2e-docker-{}", std::process::id()));
    let e = c.0.as_str();
    let made = umpio(&["init", "--virtual", "--name", e, "--docker", "--yes"]);
    if text(&made).contains("Sysbox") && made.status.code() == Some(1) {
        return;
    }
    assert_eq!(made.status.code(), Some(0), "{}", text(&made));

    assert_eq!(
        peek(
            e,
            "pgrep -x dockerd >/dev/null && echo running || echo none"
        ),
        "none"
    );
    let version = peek(e, "docker version --format '{{.Server.Version}}' 2>&1");
    assert!(
        version.chars().next().is_some_and(|c| c.is_ascii_digit()),
        "the daemon didn't answer: {version}"
    );

    // A published port answers on the env's localhost.
    let served = peek(
        e,
        "docker run -d --rm --name web -p 18080:80 nginx:alpine >/dev/null 2>&1; \
         for i in 1 2 3 4 5 6 7 8 9 10; do \
           curl -fsS -m 2 http://127.0.0.1:18080 2>/dev/null | grep -q nginx && break; sleep 1; \
         done; curl -fsS -m 2 http://127.0.0.1:18080 | grep -c nginx; docker rm -f web >/dev/null",
    );
    assert!(
        served.starts_with(|c: char| c.is_ascii_digit() && c != '0'),
        "{served}"
    );

    // An inner container goes through the gate, trusting the env's CA; a host the env doesn't
    // allow gets the gate's refusal.
    let curl = "docker run --rm curlimages/curl -sS -o /dev/null -w '%{http_code}'";
    assert_eq!(
        peek(e, &format!("{curl} https://github.com/ 2>&1 | tail -1")),
        "200"
    );
    assert_eq!(
        peek(e, &format!("{curl} https://example.com/ 2>&1 | tail -1")),
        "403"
    );

    // An image for another platform is refused in one line, naming both.
    let foreign = peek(
        e,
        &format!("docker run --rm --platform {FOREIGN} alpine:3.23 true 2>&1; echo rc=$?"),
    );
    assert!(
        foreign.contains(&format!("the image is for {FOREIGN}")) && !foreign.ends_with("rc=0"),
        "{foreign}"
    );

    // The self-test holds with the daemon running.
    let doctor = said(&["doctor"], 0);
    let tested = &doctor[doctor
        .find(&format!("env {e}: "))
        .unwrap_or_else(|| panic!("no self-test of `{e}`:\n{doctor}"))..];
    let tested = &tested[..tested[1..].find("\nenv ").map_or(tested.len(), |i| i + 1)];
    assert!(!tested.contains("FAIL"), "{tested}");

    // Images live in the env's `docker` volume, past a recreate.
    said(&["up", "-e", e, "--recreate"], 0);
    assert_eq!(
        peek(
            e,
            "docker image inspect nginx:alpine >/dev/null 2>&1 && echo kept"
        ),
        "kept"
    );
}
