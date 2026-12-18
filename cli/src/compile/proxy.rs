//! `[proxy]` into the policy's `upstream_proxy`, and its login's password into the vault's
//! `proxy` binding, which the gate and the vault read when they dial through it.

use anyhow::{Result, anyhow, bail};
use shared::creds::BindingSpec;
use shared::proxy::{PROXY_BINDING, UpstreamProxy, parse_pattern, parse_url};

use super::{Builder, Origin};
use crate::config::Proxy;

/// What sets `[proxy]` again, and its login.
const SET: &str = "`umpio proxy set <url>` writes it anew";
const LOGIN: &str = "`umpio proxy login` sets it anew";

pub(super) fn compile_proxy(b: &mut Builder, p: Option<&Proxy>) -> Result<Option<UpstreamProxy>> {
    let Some(p) = p else {
        return Ok(None);
    };
    let (host, port) = parse_url(&p.url).map_err(|e| anyhow!("[proxy] url: {e}; {SET}"))?;
    let entries = |key: &str, list: &[String]| -> Result<Vec<String>> {
        list.iter()
            .map(|e| parse_pattern(e).map_err(|e| anyhow!("[proxy] {key}: {e}; {SET}")))
            .collect()
    };
    let no_proxy = entries("no_proxy", &p.no_proxy)?;
    let private_via_proxy = entries("private_via_proxy", &p.private_via_proxy)?;
    let username = match &p.login {
        None => None,
        Some(login) => {
            let user = login.username.trim();
            if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
                bail!("[proxy] login: the username is a name without `:` (Basic login); {LOGIN}");
            }
            crate::secrets::check_ref(&login.password)
                .map_err(|e| anyhow!("[proxy] login password: {e}; {LOGIN}"))?;
            b.bind(
                PROXY_BINDING,
                BindingSpec::Static {
                    secret_ref: login.password.clone(),
                },
                Origin::Proxy,
            );
            Some(user.to_string())
        }
    };
    Ok(Some(UpstreamProxy {
        host,
        port,
        no_proxy,
        private_via_proxy,
        by_address: p.by_address,
        username,
    }))
}

#[cfg(test)]
mod tests {
    use crate::config::{EnvConfig, GlobalConfig};

    fn compiled(global: &str) -> anyhow::Result<crate::compile::Compiled> {
        let g: GlobalConfig = toml::from_str(global).unwrap();
        let mut cfg = EnvConfig::default();
        g.layer_under(&mut cfg);
        crate::compile::compile("web", &cfg, None, &[])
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
             login = { username = \"a:b\", password = \"keyring:x\" }\n");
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
