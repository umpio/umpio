//! `[proxy]` into the policy's `upstream_proxy`, and its login's password into the vault's
//! `proxy` binding, which the gate and the vault read when they dial through it. The
//! organization baseline's `[proxy]` is a requirement: under it, config.toml's adds only what
//! never loosens it (its login, more `private_via_proxy` targets, `by_address`), and its url and
//! `no_proxy` are left out, each with its line.

use anyhow::{Result, anyhow, bail};
use shared::creds::BindingSpec;
use shared::proxy::{PROXY_BINDING, UpstreamProxy, authority, parse_pattern, parse_url};

use super::{Builder, Origin};
use crate::config::{Proxy, ProxyLogin};
use crate::text::display;

/// What sets `[proxy]` again, and its login.
const SET: &str = "`umpio proxy set <url>` writes it anew";
const LOGIN: &str = "`umpio proxy login` sets it anew";
/// What removes config.toml's routing, its login kept.
const OFF: &str = "`umpio proxy off` removes it";

/// [`effective`], its login's password bound for the vault.
pub(super) fn compile_proxy(
    b: &mut Builder,
    required: Option<&Proxy>,
    own: Option<&Proxy>,
    left_out: &mut Vec<String>,
) -> Result<Option<UpstreamProxy>> {
    let proxy = effective(required, own, left_out)?;
    if proxy.as_ref().is_some_and(|p| p.username.is_some())
        && let Some(login) = own.and_then(|o| o.login.as_ref())
    {
        b.bind(
            PROXY_BINDING,
            BindingSpec::Static {
                secret_ref: login.password.clone(),
            },
            Origin::Proxy,
        );
    }
    Ok(proxy)
}

/// The proxy every dial goes through: the baseline's (`required`) with what config.toml's
/// (`own`) may add, or config.toml's alone; none where neither names a url (a login kept for
/// when one does). What of config.toml's the baseline leaves out goes in `left_out`.
pub(crate) fn effective(
    required: Option<&Proxy>,
    own: Option<&Proxy>,
    left_out: &mut Vec<String>,
) -> Result<Option<UpstreamProxy>> {
    let own_entries = |key: &str, list: &[String]| -> Result<Vec<String>> {
        list.iter()
            .map(|e| parse_pattern(e).map_err(|e| anyhow!("[proxy] {key}: {e}; {SET}")))
            .collect()
    };
    let mut proxy = match required {
        Some(required) => under_baseline(required, own, left_out)?,
        None => {
            let Some((own, url)) = own.and_then(|o| Some((o, o.url.as_ref()?))) else {
                return Ok(None);
            };
            let (host, port) = parse_url(url).map_err(|e| anyhow!("[proxy] url: {e}; {SET}"))?;
            UpstreamProxy {
                host,
                port,
                no_proxy: own_entries("no_proxy", &own.no_proxy)?,
                ..Default::default()
            }
        }
    };
    if let Some(own) = own {
        for e in own_entries("private_via_proxy", &own.private_via_proxy)? {
            if !proxy.private_via_proxy.contains(&e) {
                proxy.private_via_proxy.push(e);
            }
        }
        proxy.by_address |= own.by_address == Some(true);
        if let Some(login) = &own.login {
            proxy.username = Some(check_login(login)?);
        }
    }
    Ok(Some(proxy))
}

/// The baseline's proxy, and the lines for what of config.toml's it leaves out.
fn under_baseline(
    required: &Proxy,
    own: Option<&Proxy>,
    left_out: &mut Vec<String>,
) -> Result<UpstreamProxy> {
    // `baseline::read` checked it; a baseline built otherwise fails here as one that doesn't load.
    let baseline = |key: &str, e: String| {
        anyhow!(
            "the organization baseline's [proxy] {key}: {e}; whoever manages this machine fixes \
             it (`umpio doctor` shows it)"
        )
    };
    let url = required.url.as_deref().unwrap_or_default();
    let (host, port) = parse_url(url).map_err(|e| baseline("url", e))?;
    let entries = |key: &str, list: &[String]| -> Result<Vec<String>> {
        list.iter()
            .map(|e| parse_pattern(e).map_err(|e| baseline(key, e)))
            .collect()
    };
    let no_proxy = entries("no_proxy", &required.no_proxy)?;
    let by_address = required.by_address == Some(true);
    let at = authority(&host, port);
    if let Some(own) = own {
        if let Some(url) = &own.url
            && parse_url(url).ok() != Some((host.clone(), port))
        {
            left_out.push(format!(
                "config.toml's [proxy] url `{}` is left out: the organization baseline sends \
                 every env through {at}; {OFF}",
                display(url)
            ));
        }
        let more: Vec<String> = own
            .no_proxy
            .iter()
            .filter(|e| parse_pattern(e).map_or(true, |p| !no_proxy.contains(&p)))
            .map(|e| format!("`{}`", display(e)))
            .collect();
        if !more.is_empty() {
            left_out.push(format!(
                "config.toml's [proxy] no_proxy {} is left out: the organization baseline sends \
                 through {at} whatever its own no_proxy doesn't name; {OFF}",
                more.join(", ")
            ));
        }
        if by_address && own.by_address == Some(false) {
            left_out.push(format!(
                "config.toml's [proxy] by_address = false is left out: the organization baseline \
                 sends {at} the address the gate vetted, never the name; {OFF}"
            ));
        }
    }
    Ok(UpstreamProxy {
        host,
        port,
        no_proxy,
        private_via_proxy: entries("private_via_proxy", &required.private_via_proxy)?,
        by_address,
        username: None,
    })
}

/// The login's username, once it and its password's ref are ones the gate can use.
pub(crate) fn check_login(login: &ProxyLogin) -> Result<String> {
    let user = check_username(&login.username).map_err(|e| anyhow!("[proxy] login: {e}"))?;
    crate::secrets::check_ref(&login.password)
        .map_err(|e| anyhow!("[proxy] login password: {e}; {LOGIN}"))?;
    Ok(user)
}

/// A Basic login's username, or why it can't be one.
pub(crate) fn check_username(name: &str) -> Result<String> {
    let user = name.trim();
    if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
        bail!("the username is a name without `:` (Basic login); {LOGIN}");
    }
    Ok(user.to_string())
}

#[cfg(test)]
mod tests {
    use crate::config::{EnvConfig, GlobalConfig};

    fn compiled(global: &str) -> anyhow::Result<crate::compile::Compiled> {
        under("", global)
    }

    fn under(baseline: &str, global: &str) -> anyhow::Result<crate::compile::Compiled> {
        let g: GlobalConfig = toml::from_str(global).unwrap();
        let mut cfg = EnvConfig::default();
        g.layer_under(&mut cfg);
        cfg.baseline = crate::baseline::parse(baseline).unwrap();
        crate::compile::compile("web", &cfg, None, &[])
    }

    const BASELINE: &str = r#"
[proxy]
url = "http://proxy.corp.example:8080"
no_proxy = ["*.corp.example"]
private_via_proxy = ["*.dmz.example"]
"#;

    #[test]
    fn the_baselines_proxy_is_required_and_config_toml_only_adds_what_never_loosens_it() {
        let c = under(
            &format!("{BASELINE}by_address = true\n"),
            r#"
[proxy]
url = "http://px.home.example:3128"
no_proxy = ["*.corp.example", "*.lab.example", "10.0.0.0/8"]
private_via_proxy = ["*.dmz.example", "10.1.0.0/16"]
by_address = false
login = { username = "jdoe", password = "keyring:umpio/proxy" }
"#,
        )
        .unwrap();
        let p = c.policy.upstream_proxy.clone().unwrap();
        assert_eq!((p.host.as_str(), p.port), ("proxy.corp.example", 8080));
        assert_eq!(p.no_proxy, ["*.corp.example"]);
        assert_eq!(p.private_via_proxy, ["*.dmz.example", "10.1.0.0/16"]);
        assert!(p.by_address);
        assert_eq!(p.username.as_deref(), Some("jdoe"));
        assert!(c.bindings.contains_key(shared::proxy::PROXY_BINDING));
        let left: Vec<&str> = c.left_out.iter().map(String::as_str).collect();
        assert_eq!(left.len(), 3, "{left:#?}");
        for (line, says) in left.iter().zip([
            "config.toml's [proxy] url `http://px.home.example:3128` is left out",
            "config.toml's [proxy] no_proxy `*.lab.example`, `10.0.0.0/8` is left out",
            "config.toml's [proxy] by_address = false is left out",
        ]) {
            assert!(line.starts_with(says), "{line}");
            assert!(line.ends_with("; `umpio proxy off` removes it"), "{line}");
        }
    }

    #[test]
    fn under_the_baseline_a_login_alone_or_the_same_url_is_left_out_of_nothing() {
        for global in [
            "[proxy]\nlogin = { username = \"jdoe\", password = \"keyring:umpio/proxy\" }\n",
            "[proxy]\nurl = \"http://PROXY.corp.example:8080\"\nby_address = true\n",
            "",
        ] {
            let c = under(BASELINE, global).unwrap();
            let p = c.policy.upstream_proxy.clone().unwrap();
            assert_eq!(p.authority(), "proxy.corp.example:8080", "{global}");
            assert_eq!(p.by_address, global.contains("by_address"), "{global}");
            assert!(c.left_out.is_empty(), "{global}: {:?}", c.left_out);
        }
    }

    #[test]
    fn a_login_without_a_url_or_baseline_is_kept_for_one_and_goes_nowhere() {
        let c = compiled(
            "[proxy]\nlogin = { username = \"jdoe\", password = \"keyring:umpio/proxy\" }\n",
        )
        .unwrap();
        assert!(c.policy.upstream_proxy.is_none());
        assert!(!c.bindings.contains_key(shared::proxy::PROXY_BINDING));
        assert!(!c.vault_refs().contains("keyring:umpio/proxy"));
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    }

    #[test]
    fn config_tomls_proxy_reaches_the_policy_and_its_password_the_vault() {
        let c = compiled(
            r#"
[proxy]
url = "http://Proxy.Corp.Example:8080"
no_proxy = ["*.corp.example", "10.0.0.0/8"]
private_via_proxy = ["*.dmz.example"]
login = { username = "jdoe", password = "keyring:umpio/proxy" }
"#,
        )
        .unwrap();
        let p = c.policy.upstream_proxy.clone().unwrap();
        assert_eq!((p.host.as_str(), p.port), ("proxy.corp.example", 8080));
        assert_eq!(p.no_proxy, ["*.corp.example", "10.0.0.0/8"]);
        assert_eq!(p.private_via_proxy, ["*.dmz.example"]);
        assert_eq!(p.username.as_deref(), Some("jdoe"));
        assert!(!p.by_address);
        assert_eq!(
            c.bindings[shared::proxy::PROXY_BINDING].secret_ref(),
            "keyring:umpio/proxy"
        );
        assert!(c.vault_refs().contains("keyring:umpio/proxy"));
        // The password goes to the proxy only: no injection names its binding.
        assert!(
            c.policy
                .injections
                .iter()
                .all(|i| i.binding != shared::proxy::PROXY_BINDING)
        );
    }

    #[test]
    fn no_proxy_without_a_login_has_no_binding() {
        let c = compiled("[proxy]\nurl = \"http://localhost:3128\"\n").unwrap();
        let p = c.policy.upstream_proxy.clone().unwrap();
        assert_eq!(p.host, shared::THIS_MACHINE);
        assert!(p.username.is_none());
        assert!(!c.bindings.contains_key(shared::proxy::PROXY_BINDING));
        assert!(compiled("").unwrap().policy.upstream_proxy.is_none());
    }

    #[test]
    fn a_wrong_entry_names_its_key() {
        let err = |toml: &str| compiled(toml).err().unwrap().to_string();
        let e = err("[proxy]\nurl = \"http://proxy:8080\"\nno_proxy = [\".corp.example\"]\n");
        assert!(e.starts_with("[proxy] no_proxy: `.corp.example`"), "{e}");
        let e = err("[proxy]\nurl = \"https://proxy:8443\"\n");
        assert!(e.starts_with("[proxy] url:"), "{e}");
        assert!(
            e.ends_with("; `umpio proxy set <url>` writes it anew"),
            "{e}"
        );
        let e = err("[proxy]\nurl = \"http://proxy:8080\"\n\
             login = { username = \"a:b\", password = \"keyring:umpio/proxy\" }\n");
        assert!(e.contains("without `:`"), "{e}");
        let e = err("[proxy]\nurl = \"http://proxy:8080\"\n\
             login = { username = \"jdoe\", password = \"hunter2\" }\n");
        assert!(e.starts_with("[proxy] login password:"), "{e}");
    }

    #[test]
    fn an_env_file_names_no_proxy() {
        let e = toml::from_str::<EnvConfig>("[proxy]\nurl = \"http://proxy:8080\"\n")
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("proxy"), "{e}");
    }
}
