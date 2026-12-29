//! The organization baseline: one file that whoever manages this machine writes
//! ([`crate::paths::baseline`]) and no env file, `umpio.toml`, request or approval loosens.
//! Every entry point asks this module: `compile` leaves out what it refuses of a config,
//! `rules::risks` refuses a rule it refuses, and opening egress, choosing isolation and `up`
//! ask it before they act. A file that doesn't load fails every one of them.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use shared::policy::{Mode, Rule};

use crate::config::{Isolation, Proxy};
use crate::runtime::Flavor;

/// What the baseline holds. With no file it holds nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    /// The file's format (`format.rs`).
    #[serde(default, skip_serializing)]
    version: Option<u32>,
    /// `false`: no rule for every host or address, and no open egress.
    #[serde(default = "yes")]
    pub any_host: bool,
    /// `false`: nothing passes the gate unread: no tunnel rule or request, no git over SSH.
    #[serde(default = "yes")]
    pub tunnels: bool,
    /// `true`: every env on gVisor; Apple's `container`, a VM per container, counts.
    #[serde(default)]
    pub gvisor: bool,
    /// `false`: no env runs a Docker daemon inside (`docker = true`).
    #[serde(default = "yes")]
    pub docker: bool,
    /// The company proxy every env goes through, which config.toml's `[proxy]` only adds to
    /// (`compile/proxy.rs`); it holds no login, a person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
    /// CA files of this machine the gate and every env trust for every host, before
    /// config.toml's `cas`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cas: Vec<String>,
    /// The file it was read from; `None` without one.
    #[serde(default, skip_deserializing)]
    pub path: Option<PathBuf>,
}

fn yes() -> bool {
    true
}

impl Default for Baseline {
    fn default() -> Self {
        Baseline {
            version: None,
            any_host: true,
            tunnels: true,
            gvisor: false,
            docker: true,
            proxy: None,
            cas: Vec::new(),
            path: None,
        }
    }
}

/// What the baseline refuses of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It covers every host (`*`) or every address of a family (`0.0.0.0/0`).
    EveryHost,
    /// The gate passes it unread.
    Tunnel,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::EveryHost => "the organization baseline refuses a rule for every host",
            Refusal::Tunnel => "the organization baseline refuses uninspected tunnels",
        })
    }
}

/// The baseline of this machine: none without its file.
pub fn load() -> Result<Baseline> {
    load_from(&crate::paths::baseline())
}

fn load_from(path: &Path) -> Result<Baseline> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Baseline::default()),
        Err(e) => return Err(broken(path, &e.to_string())),
    };
    let b = read(path, &text).map_err(|why| broken(path, &why))?;
    for file in &b.cas {
        crate::compile::ca_file("cas", file).map_err(|e| broken(path, &format!("{e:#}")))?;
    }
    Ok(b)
}

/// The error of a baseline that doesn't load: every command it binds fails with it.
fn broken(path: &Path, why: &str) -> anyhow::Error {
    anyhow!(
        "the organization baseline {} doesn't load ({}); whoever manages this machine fixes it \
         (`umpio doctor` shows it)",
        path.display(),
        crate::text::display(why)
    )
}

/// A baseline's text, as the docs' tests read one.
#[cfg(test)]
pub fn parse(text: &str) -> Result<Baseline> {
    read(Path::new("baseline.toml"), text).map_err(anyhow::Error::msg)
}

/// The file at `path`, or why it doesn't load, in a line.
fn read(path: &Path, text: &str) -> std::result::Result<Baseline, String> {
    let at = |e: toml::de::Error| match e.span() {
        Some(s) => format!(
            "line {}: {}",
            text[..s.start].matches('\n').count() + 1,
            e.message()
        ),
        None => e.message().to_string(),
    };
    toml::from_str::<toml::Table>(text).map_err(at)?;
    // Refuses a newer format, whose keys this version would misread; none changed since.
    crate::format::upgrade(path, text).map_err(|e| e.to_string())?;
    let b: Baseline = toml::from_str(text).map_err(at)?;
    if let Some(p) = &b.proxy {
        check_proxy(p)?;
    }
    // From the root: a file read relative to whoever runs umpio would differ per user. A
    // Windows path without its drive counts, as the docs' examples are tested there too.
    if let Some(f) = b.cas.iter().find(|f| !Path::new(f).has_root()) {
        return Err(format!(
            "cas: `{}` is a path from a folder; a CA file of this machine's is named whole",
            crate::text::display(f)
        ));
    }
    Ok(Baseline {
        path: Some(path.to_path_buf()),
        ..b
    })
}

/// Why the baseline's `[proxy]` can't be used, if it can't: `compile` reads it again.
fn check_proxy(p: &Proxy) -> std::result::Result<(), String> {
    use shared::proxy::{parse_pattern, parse_url};
    if p.login.is_some() {
        return Err("[proxy] login: a login is a person's, in config.toml's [proxy]".into());
    }
    let Some(url) = &p.url else {
        return Err("[proxy] names no url".into());
    };
    parse_url(url).map_err(|e| format!("[proxy] url: {e}"))?;
    for (key, list) in [
        ("no_proxy", &p.no_proxy),
        ("private_via_proxy", &p.private_via_proxy),
    ] {
        for e in list {
            parse_pattern(e).map_err(|e| format!("[proxy] {key}: {e}"))?;
        }
    }
    Ok(())
}

impl Baseline {
    /// What it refuses of `rule`, if anything.
    pub fn refuses(&self, rule: &Rule) -> Option<Refusal> {
        if !self.any_host && every_host(&rule.host) {
            return Some(Refusal::EveryHost);
        }
        if !self.tunnels && rule.mode == Mode::Tunnel {
            return Some(Refusal::Tunnel);
        }
        None
    }

    /// Why it refuses open egress, which reaches every HTTP(S) host, if it does.
    pub fn refuses_open(&self) -> Option<&'static str> {
        (!self.any_host).then_some("the organization baseline refuses open egress")
    }

    /// Whether it refuses git over SSH, whose sessions the gate passes unread to the hosts an
    /// SSH credential names, where any key of the sandbox's own logs in too.
    pub fn refuses_ssh(&self) -> Option<Refusal> {
        (!self.tunnels).then_some(Refusal::Tunnel)
    }

    /// Why it refuses Docker inside an env, if it does.
    pub fn refuses_docker(&self) -> Option<&'static str> {
        (!self.docker).then_some("the organization baseline refuses Docker inside an env")
    }

    /// The isolation of an env that chose `chosen`.
    pub fn isolation(&self, chosen: Isolation) -> Isolation {
        if self.gvisor {
            Isolation::Gvisor
        } else {
            chosen
        }
    }

    /// Why choosing `isolation` for an env on `flavor` is refused, if it is.
    pub fn refuses_isolation(&self, flavor: Flavor, isolation: Isolation) -> Option<&'static str> {
        (self.gvisor && flavor != Flavor::Apple && isolation == Isolation::Container)
            .then_some("the organization baseline runs every env on gVisor")
    }

    /// Why an env can't start on `flavor`, if it can't: gVisor is wanted, and it is set up
    /// on podman only (`gvisor_set_up`).
    pub fn refuses_start(&self, flavor: Flavor, gvisor_set_up: bool) -> Option<String> {
        if !self.gvisor || gvisor_set_up {
            return None;
        }
        match flavor {
            Flavor::Apple => None,
            Flavor::Podman => Some(
                "the organization baseline runs every env on gVisor, which isn't set up: `umpio \
                 setup` sets it up"
                    .into(),
            ),
            Flavor::Docker => Some(
                "the organization baseline runs every env on gVisor, which umpio sets up on \
                 podman, not Docker: `umpio setup --runtime podman`"
                    .into(),
            ),
        }
    }

    /// What it holds, for `status` and `doctor`.
    pub fn describe(&self) -> String {
        let proxy = (self.proxy.as_ref())
            .and_then(|p| shared::proxy::parse_url(p.url.as_deref()?).ok())
            .map(|(host, port)| {
                let at = shared::proxy::authority(&host, port);
                format!("every env through the company proxy {at}")
            });
        let cas = (!self.cas.is_empty()).then(|| {
            let files: Vec<String> = self.cas.iter().map(|f| crate::text::display(f)).collect();
            format!("the CAs in {} for every host", files.join(", "))
        });
        let held: Vec<String> = [
            (!self.any_host).then(|| "no rule for every host or open egress".to_string()),
            (!self.tunnels).then(|| "no uninspected tunnel or git over SSH".to_string()),
            self.gvisor.then(|| "every env on gVisor".to_string()),
            (!self.docker).then(|| "no Docker inside an env".to_string()),
            proxy,
            cas,
        ]
        .into_iter()
        .flatten()
        .collect();
        if held.is_empty() {
            "holds nothing".into()
        } else {
            held.join(", ")
        }
    }
}

/// Whether host pattern `pattern` covers every host, or every address of IPv4 or IPv6.
fn every_host(pattern: &str) -> bool {
    use shared::host::{host_matches, normalize_pattern};
    let Some(p) = normalize_pattern(pattern) else {
        return false;
    };
    let families = [
        ("0.0.0.0", "255.255.255.255"),
        ("::", "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
    ];
    p == "*"
        || families
            .iter()
            .any(|(first, last)| host_matches(&p, first) && host_matches(&p, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(text: &str) -> Baseline {
        parse(text).unwrap()
    }

    fn rule(host: &str, mode: Mode) -> Rule {
        Rule {
            host: host.into(),
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn a_rule_for_every_host_or_address_is_refused_and_a_wildcard_under_a_domain_is_not() {
        let b = held("any_host = false\n");
        for every in ["*", "0.0.0.0/0", "::/0"] {
            assert_eq!(
                b.refuses(&rule(every, Mode::Inspect)),
                Some(Refusal::EveryHost),
                "{every}"
            );
        }
        for some in ["*.example.com", "docs.rs", "10.0.0.0/8", "0.0.0.0/1"] {
            assert_eq!(b.refuses(&rule(some, Mode::Inspect)), None, "{some}");
        }
        assert_eq!(Baseline::default().refuses(&rule("*", Mode::Tunnel)), None);
    }

    #[test]
    fn a_tunnel_is_refused_and_the_same_rule_inspected_is_not() {
        let b = held("tunnels = false\n");
        let db = rule("db.example.com", Mode::Tunnel);
        assert_eq!(b.refuses(&db), Some(Refusal::Tunnel));
        assert_eq!(b.refuses_ssh(), Some(Refusal::Tunnel));
        assert_eq!(b.refuses(&rule("db.example.com", Mode::Inspect)), None);
        assert_eq!(b.refuses(&rule("*", Mode::Inspect)), None);
        assert_eq!(held("").refuses(&db), None);
        assert_eq!(held("").refuses_ssh(), None);
    }

    #[test]
    fn open_egress_goes_with_any_host() {
        assert!(held("any_host = false\n").refuses_open().is_some());
        assert!(
            held("tunnels = false\ngvisor = true\n")
                .refuses_open()
                .is_none()
        );
    }

    #[test]
    fn gvisor_binds_podman_and_docker_and_apples_vms_count() {
        let b = held("gvisor = true\n");
        for flavor in [Flavor::Podman, Flavor::Docker] {
            assert!(b.refuses_isolation(flavor, Isolation::Container).is_some());
            assert!(b.refuses_isolation(flavor, Isolation::Gvisor).is_none());
        }
        assert!(
            b.refuses_isolation(Flavor::Apple, Isolation::Container)
                .is_none()
        );
        assert_eq!(b.isolation(Isolation::Container), Isolation::Gvisor);
        assert_eq!(
            Baseline::default().isolation(Isolation::Container),
            Isolation::Container
        );

        let podman = b.refuses_start(Flavor::Podman, false).unwrap();
        assert!(podman.contains("`umpio setup`"), "{podman}");
        assert!(b.refuses_start(Flavor::Podman, true).is_none());
        let docker = b.refuses_start(Flavor::Docker, false).unwrap();
        assert!(
            docker.contains("`umpio setup --runtime podman`"),
            "{docker}"
        );
        assert!(b.refuses_start(Flavor::Apple, false).is_none());
        assert!(
            Baseline::default()
                .refuses_start(Flavor::Docker, false)
                .is_none()
        );
    }

    #[test]
    fn a_proxy_it_cant_use_or_a_login_doesnt_load() {
        for (text, why) in [
            (
                "[proxy]\nurl = \"http://p:8080\"\nlogin = { username = \"a\", password = \"env:P\" }\n",
                "[proxy] login: a login is a person's",
            ),
            (
                "[proxy]\nno_proxy = [\"*.corp.example\"]\n",
                "[proxy] names no url",
            ),
            ("[proxy]\nurl = \"https://p:8443\"\n", "[proxy] url:"),
            (
                "[proxy]\nurl = \"http://p:8080\"\nprivate_via_proxy = [\".dmz\"]\n",
                "[proxy] private_via_proxy:",
            ),
            (
                "cas = [\"corp.pem\"]\n",
                "cas: `corp.pem` is a path from a folder",
            ),
        ] {
            let e = parse(text).unwrap_err().to_string();
            assert!(e.contains(why), "{why}: {e}");
        }
    }

    #[test]
    fn its_cas_load_only_as_certificates_and_it_names_them_and_the_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baseline.toml");
        let ca = dir.path().join("corp.pem");
        let text = format!(
            "cas = ['{}']\n[proxy]\nurl = \"http://Proxy.Corp.Example:8080\"\n",
            ca.display()
        );
        std::fs::write(&path, &text).unwrap();
        let e = load_from(&path).unwrap_err().to_string();
        assert!(
            e.contains("read its CA") && e.contains("`umpio doctor`"),
            "{e}"
        );
        std::fs::write(&ca, "not a certificate\n").unwrap();
        let e = load_from(&path).unwrap_err().to_string();
        assert!(e.contains("holds no PEM certificate"), "{e}");

        std::fs::write(&ca, crate::trust::tests::ca_pem("Corp Root")).unwrap();
        let b = load_from(&path).unwrap();
        assert_eq!(
            b.describe(),
            format!(
                "every env through the company proxy proxy.corp.example:8080, the CAs in {} for \
                 every host",
                ca.display()
            )
        );
    }

    #[test]
    fn no_file_holds_nothing_and_one_that_doesnt_load_says_where_and_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baseline.toml");
        assert_eq!(load_from(&path).unwrap(), Baseline::default());

        std::fs::write(&path, "version = 2\nany_host = false\n").unwrap();
        let b = load_from(&path).unwrap();
        assert!(!b.any_host && b.tunnels && !b.gvisor);
        assert_eq!(b.path.as_deref(), Some(path.as_path()));
        assert_eq!(b.describe(), "no rule for every host or open egress");

        for (text, why) in [
            (
                "any_host = false\ntunels = false\n",
                "line 2: unknown field `tunels`",
            ),
            ("gvisor = yes\n", "line 1:"),
            ("version = 99\n", "from a newer umpio"),
        ] {
            std::fs::write(&path, text).unwrap();
            let e = load_from(&path).unwrap_err().to_string();
            for want in [why, &path.display().to_string(), "`umpio doctor`"] {
                assert!(e.contains(want), "{want}: {e}");
            }
            assert!(!e.contains('\n'), "{e}");
        }
    }
}
