//! The proxy this machine's own settings name: the proxy variables, macOS's network settings
//! (`scutil --proxy`) and Windows's Internet Settings, for setup's offer and doctor's
//! comparison. A PAC file is only named: umpio never runs one, nor discovers one by WPAD,
//! which anyone on the network can answer.

use shared::proxy::{parse_pattern, parse_url};

/// A proxy this machine's settings name.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Where it was read: `HTTPS_PROXY`, macOS's network settings, …
    pub from: String,
    /// `http://<host>:<port>`, without a login.
    pub url: String,
    /// What goes direct, in `[proxy]`'s form; an entry with no such form is left out.
    pub no_proxy: Vec<String>,
    /// The setting held a login (`user:password@`), which stays out of config.toml.
    pub had_login: bool,
}

/// What this machine's settings say.
#[derive(Debug, Default, PartialEq)]
pub struct System {
    pub proxy: Option<Found>,
    /// A PAC file that picks the proxy: its URL, or that the settings look for one.
    pub pac: Option<String>,
}

/// The proxy the variables name, else the one the OS's settings do; a PAC file the OS's
/// settings name.
pub fn system() -> System {
    let vars = from_vars(|k| std::env::var(k).ok());
    let os = os_settings();
    System {
        proxy: vars.proxy.or(os.proxy),
        pac: os.pac,
    }
}

#[cfg(target_os = "macos")]
fn os_settings() -> System {
    run("scutil", &["--proxy"]).map_or_else(System::default, |t| from_scutil(&t))
}

#[cfg(windows)]
fn os_settings() -> System {
    run(
        "reg",
        &[
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ],
    )
    .map_or_else(System::default, |t| from_registry(&t))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_settings() -> System {
    System::default()
}

#[cfg(any(target_os = "macos", windows))]
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What the proxy variables say, read through `get`: `https_proxy` before `http_proxy` and
/// `all_proxy`, each name in lowercase first, as curl reads them. `NO_PROXY=*` sends
/// everything direct, so no proxy.
pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> System {
    let names = [
        "https_proxy",
        "HTTPS_PROXY",
        "http_proxy",
        "HTTP_PROXY",
        "all_proxy",
        "ALL_PROXY",
    ];
    let Some((name, value)) = names
        .iter()
        .find_map(|n| Some((*n, get(n).filter(|v| !v.trim().is_empty())?)))
    else {
        return System::default();
    };
    let no_proxy = get("no_proxy")
        .or_else(|| get("NO_PROXY"))
        .unwrap_or_default();
    let entries: Vec<&str> = no_proxy.split(',').map(str::trim).collect();
    if entries.contains(&"*") {
        return System::default();
    }
    let Some((url, had_login)) = proxy_url(&value) else {
        return System::default();
    };
    System {
        proxy: Some(Found {
            from: name.to_ascii_uppercase(),
            url,
            // A bare name covers the names under it too, as curl and Go read it.
            no_proxy: direct(entries, true),
            had_login,
        }),
        pac: None,
    }
}

/// `value` as `[proxy]`'s `url` (`http://` added where it has no scheme), and whether it
/// held a login, which is left out. `None` for what the gate doesn't speak: HTTPS or SOCKS to
/// the proxy, or no port.
fn proxy_url(value: &str) -> Option<(String, bool)> {
    let v = value.trim();
    let rest = match v.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
        Some(_) => return None,
        None => v,
    };
    let rest = rest.trim_end_matches('/');
    let (had_login, authority) = match rest.rsplit_once('@') {
        Some((_, a)) => (true, a),
        None => (false, rest),
    };
    let url = format!("http://{authority}");
    parse_url(&url).ok()?;
    Some((url, had_login))
}

/// `entries` in `[proxy]`'s form: `.corp.example` as `corp.example` and `*.corp.example`, a
/// bare name with the names under it where `bare_covers_below`, a port dropped (an entry covers
/// every port), and what this machine is or has no such form left out.
fn direct<'a>(entries: impl IntoIterator<Item = &'a str>, bare_covers_below: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |e: String| {
        if let Ok(p) = parse_pattern(&e)
            && !this_machine(&p)
            && !out.contains(&p)
        {
            out.push(p);
        }
    };
    for e in entries {
        let e = without_port(e.trim());
        if e.is_empty() {
            continue;
        }
        if let Some(domain) = e.strip_prefix('.') {
            add(domain.to_string());
            add(format!("*.{domain}"));
        } else if e.starts_with("*.") || e.contains('/') || e.parse::<std::net::IpAddr>().is_ok() {
            add(e.to_string());
        } else {
            add(e.to_string());
            if bare_covers_below && e.contains('.') {
                add(format!("*.{e}"));
            }
        }
    }
    out
}

/// `entry` without a `:port`; an IPv6 address keeps its colons.
fn without_port(entry: &str) -> &str {
    if entry.parse::<std::net::IpAddr>().is_ok() || entry.contains('/') {
        return entry;
    }
    let entry = entry.trim_start_matches('[');
    match entry.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host.trim_end_matches(']'),
        _ => entry,
    }
}

/// Whether a pattern is this machine, which goes direct anyway.
fn this_machine(p: &str) -> bool {
    p == "localhost"
        || p == "*.localhost"
        || p.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
        || p.starts_with("127.")
}

/// `scutil --proxy`'s dictionary: the HTTPS proxy, else the HTTP one, its exceptions, and a
/// PAC file.
#[cfg(any(target_os = "macos", test))]
pub fn from_scutil(text: &str) -> System {
    let mut keys: Vec<(String, String)> = Vec::new();
    let mut exceptions: Vec<String> = Vec::new();
    let mut in_list = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("ExceptionsList") {
            in_list = true;
            continue;
        }
        if in_list {
            if line.starts_with('}') {
                in_list = false;
            } else if let Some((_, v)) = line.split_once(" : ") {
                exceptions.push(v.trim().to_string());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(" : ") {
            keys.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let key = |k: &str| keys.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let on = |k: &str| key(k) == Some("1");
    let proxy = ["HTTPS", "HTTP"].iter().find_map(|kind| {
        if !on(&format!("{kind}Enable")) {
            return None;
        }
        let host = key(&format!("{kind}Proxy"))?;
        let port = key(&format!("{kind}Port"))?;
        let (url, _) = proxy_url(&format!("{host}:{port}"))?;
        let cidrs: Vec<String> = exceptions.iter().map(|e| short_cidr(e)).collect();
        Some(Found {
            from: "macOS's network settings".into(),
            url,
            no_proxy: direct(cidrs.iter().map(String::as_str), false),
            had_login: false,
        })
    });
    let pac = if on("ProxyAutoConfigEnable") {
        key("ProxyAutoConfigURLString").map(str::to_string)
    } else if on("ProxyAutoDiscoveryEnable") {
        Some("one it looks for on the network (WPAD)".into())
    } else {
        None
    };
    System { proxy, pac }
}

/// macOS's short CIDR (`169.254/16`) written whole (`169.254.0.0/16`).
#[cfg(any(target_os = "macos", test))]
fn short_cidr(entry: &str) -> String {
    let Some((addr, bits)) = entry.split_once('/') else {
        return entry.to_string();
    };
    let parts = addr.split('.').count();
    if (1..4).contains(&parts) && addr.split('.').all(|p| p.parse::<u8>().is_ok()) {
        format!("{addr}{}/{bits}", ".0".repeat(4 - parts))
    } else {
        entry.to_string()
    }
}

/// `reg query` of Internet Settings: the proxy where `ProxyEnable` is on (`ProxyServer`, one
/// for all or `https=…;http=…`), `ProxyOverride`'s hosts, and `AutoConfigURL`.
#[cfg(any(windows, test))]
pub fn from_registry(text: &str) -> System {
    let value = |name: &str| {
        text.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next()? == name).then(|| {
                words.next();
                words.collect::<Vec<_>>().join(" ")
            })
        })
    };
    let enabled = value("ProxyEnable").is_some_and(|v| v.trim() == "0x1");
    let proxy = value("ProxyServer").filter(|_| enabled).and_then(|server| {
        let pick = if server.contains('=') {
            let of = |kind: &str| {
                server.split(';').find_map(|p| {
                    let (k, v) = p.split_once('=')?;
                    k.trim()
                        .eq_ignore_ascii_case(kind)
                        .then(|| v.trim().to_string())
                })
            };
            of("https").or_else(|| of("http"))?
        } else {
            server
        };
        let (url, had_login) = proxy_url(&pick)?;
        let override_list = value("ProxyOverride").unwrap_or_default();
        let entries: Vec<String> = override_list
            .split(';')
            .filter(|e| !e.trim().eq_ignore_ascii_case("<local>"))
            .map(ip_wildcard)
            .collect();
        Some(Found {
            from: "Windows's Internet Settings".into(),
            url,
            no_proxy: direct(entries.iter().map(String::as_str), false),
            had_login,
        })
    });
    System {
        proxy,
        pac: value("AutoConfigURL").filter(|v| !v.trim().is_empty()),
    }
}

/// Windows's address wildcard (`10.*`, `192.168.*`) as a CIDR; anything else as it is.
#[cfg(any(windows, test))]
fn ip_wildcard(entry: &str) -> String {
    let e = entry.trim();
    let Some(prefix) = e.strip_suffix(".*") else {
        return e.to_string();
    };
    let octets: Vec<&str> = prefix.split('.').collect();
    if (1..4).contains(&octets.len()) && octets.iter().all(|o| o.parse::<u8>().is_ok()) {
        format!(
            "{prefix}{}/{}",
            ".0".repeat(4 - octets.len()),
            octets.len() * 8
        )
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> System {
        from_vars(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn the_variables_give_the_https_proxy_first_its_login_left_out() {
        let s = vars(&[
            ("HTTP_PROXY", "http://other:3128"),
            ("https_proxy", "http://jdoe:s3cret@Proxy.Corp.Example:8080/"),
            (
                "NO_PROXY",
                "localhost,127.0.0.1,::1,.corp.example,intra.example:8443,10.0.0.0/8,\
                 *.dmz.example,192.168.1.5",
            ),
        ]);
        let p = s.proxy.unwrap();
        assert_eq!(p.from, "HTTPS_PROXY");
        assert_eq!(p.url, "http://Proxy.Corp.Example:8080");
        assert!(p.had_login);
        assert!(!p.url.contains("s3cret"));
        assert_eq!(
            p.no_proxy,
            [
                "corp.example",
                "*.corp.example",
                "intra.example",
                "*.intra.example",
                "10.0.0.0/8",
                "*.dmz.example",
                "192.168.1.5"
            ]
        );
        assert_eq!(
            vars(&[("HTTP_PROXY", "proxy:3128")]).proxy.unwrap().url,
            "http://proxy:3128"
        );
    }

    #[test]
    fn what_the_gate_doesnt_speak_or_no_proxy_star_gives_no_proxy() {
        for pairs in [
            &[("https_proxy", "socks5://proxy:1080")][..],
            &[("https_proxy", "https://proxy:8443")],
            &[("https_proxy", "http://proxy")],
            &[("https_proxy", "http://proxy:8080"), ("no_proxy", "*")],
            &[("https_proxy", " ")],
            &[],
        ] {
            assert_eq!(vars(pairs), System::default(), "{pairs:?}");
        }
    }

    const SCUTIL: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
    2 : corp.example
    3 : localhost
  }
  ExcludeSimpleHostnames : 1
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 3128
  HTTPProxy : http-only.corp.example
  HTTPSEnable : 1
  HTTPSPort : 8080
  HTTPSProxy : proxy.corp.example
  ProxyAutoConfigEnable : 1
  ProxyAutoConfigURLString : http://wpad.corp.example/proxy.pac
}
";

    #[test]
    fn scutil_gives_the_https_proxy_its_exceptions_and_a_pac_file() {
        let s = from_scutil(SCUTIL);
        let p = s.proxy.unwrap();
        assert_eq!(p.url, "http://proxy.corp.example:8080");
        assert_eq!(p.from, "macOS's network settings");
        assert_eq!(p.no_proxy, ["*.local", "169.254.0.0/16", "corp.example"]);
        assert_eq!(s.pac.as_deref(), Some("http://wpad.corp.example/proxy.pac"));

        let http_only = SCUTIL.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        assert_eq!(
            from_scutil(&http_only).proxy.unwrap().url,
            "http://http-only.corp.example:3128"
        );
        let none = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  \
                    ProxyAutoDiscoveryEnable : 1\n}\n";
        let s = from_scutil(none);
        assert_eq!(s.proxy, None);
        assert!(s.pac.unwrap().contains("WPAD"));
    }

    #[test]
    fn the_registry_gives_the_proxy_for_https_its_overrides_and_a_pac_file() {
        let reg = "
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings
    ProxyEnable    REG_DWORD    0x1
    ProxyServer    REG_SZ    http=web.corp.example:3128;https=proxy.corp.example:8080;ftp=ftp:21
    ProxyOverride    REG_SZ    *.corp.example;10.*;192.168.*;<local>
    AutoConfigURL    REG_SZ    http://wpad/proxy.pac
";
        let s = from_registry(reg);
        let p = s.proxy.unwrap();
        assert_eq!(p.url, "http://proxy.corp.example:8080");
        assert_eq!(
            p.no_proxy,
            ["*.corp.example", "10.0.0.0/8", "192.168.0.0/16"]
        );
        assert_eq!(s.pac.as_deref(), Some("http://wpad/proxy.pac"));

        let one = reg
            .replace(
                "http=web.corp.example:3128;https=proxy.corp.example:8080;ftp=ftp:21",
                "proxy.corp.example:8080",
            )
            .replace("AutoConfigURL", "Unrelated");
        let s = from_registry(&one);
        assert_eq!(s.proxy.unwrap().url, "http://proxy.corp.example:8080");
        assert_eq!(s.pac, None);
        let off = reg.replace("0x1", "0x0");
        assert_eq!(from_registry(&off).proxy, None);
    }
}
