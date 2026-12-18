//! `umpio proxy`: config.toml's `[proxy]`, the company proxy every env's egress goes through,
//! shown with what the organization baseline requires of it (`compile/proxy.rs` makes the
//! policy's), set, given a login, or removed; each change applied to the envs that run.

use std::process::ExitCode;

use anyhow::{Result, anyhow, bail};
use shared::proxy::{UpstreamProxy, parse_pattern, parse_url};

use crate::baseline::Baseline;
use crate::config::{self, GlobalConfig, Proxy, ProxyLogin};
use crate::env::Ctx;
use crate::paths::Paths;
use crate::text::display;

/// What `umpio proxy set` writes.
pub struct SetOpts {
    pub url: Option<String>,
    pub no_proxy: Vec<String>,
    pub private_via_proxy: Vec<String>,
    pub by_address: bool,
}

const SCRIPTED_LOGIN: &str = "`umpio proxy login --username <name> --password <REF>`";

/// `umpio proxy`: the proxy envs go through, where it is set, and what goes direct.
pub fn show() -> Result<ExitCode> {
    let paths = Paths::get()?;
    let global = config::load_global(&paths)?;
    let baseline = crate::baseline::load()?;
    let (title, rows) = described(&global, &baseline)?;
    block!(
        "{}",
        crate::prompt::rows(&title, &rows, crate::text::columns())
    );
    Ok(ExitCode::SUCCESS)
}

/// `umpio proxy set`: config.toml's `[proxy]` anew, its login kept. Under the baseline's proxy
/// it holds only what adds to that.
pub fn set(o: SetOpts) -> Result<ExitCode> {
    let paths = Paths::get()?;
    let mut global = config::load_global(&paths)?;
    let baseline = crate::baseline::load()?;
    let url = match (required(&baseline)?, o.url) {
        (None, None) => bail!("name the proxy: `umpio proxy set http://<host>:<port>`"),
        (None, Some(url)) => {
            parse_url(&url).map_err(|e| anyhow!("{e}: `umpio proxy set http://<host>:<port>`"))?;
            Some(url.trim().to_string())
        }
        (Some(at), url) => {
            if let Some(url) = url
                && parse_url(&url)
                    .ok()
                    .map(|(h, p)| shared::proxy::authority(&h, p))
                    != Some(at.clone())
            {
                bail!(
                    "the organization baseline sends every env through {at}, which config.toml \
                     can't replace; `umpio proxy set --private-via-proxy <target>` or \
                     `--by-address` adds to it"
                );
            }
            if !o.no_proxy.is_empty() {
                bail!(
                    "what goes direct is the organization baseline's to say (`umpio proxy` shows \
                     it); config.toml adds `--private-via-proxy` and `--by-address` to its proxy"
                );
            }
            None
        }
    };
    let entries = |flag: &str, list: Vec<String>| -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for e in list.iter().filter(|e| !e.trim().is_empty()) {
            let p = parse_pattern(e).map_err(|why| anyhow!("`--{flag}` {why}"))?;
            if !out.contains(&p) {
                out.push(p);
            }
        }
        Ok(out)
    };
    let new = Proxy {
        url,
        no_proxy: entries("no-proxy", o.no_proxy)?,
        private_via_proxy: entries("private-via-proxy", o.private_via_proxy)?,
        by_address: o.by_address.then_some(true),
        login: global.proxy.take().and_then(|p| p.login),
    };
    crate::compile::proxy_route(baseline.proxy.as_ref(), Some(&new), &mut Vec::new())?;
    global.proxy = Some(new);
    config::save_global(&paths, &global)?;
    let (title, mut rows) = described(&global, &baseline)?;
    let applies = apply(paths, global);
    rows.insert(rows.len() - 1, ("applies", applies));
    block!(
        "{}",
        crate::prompt::rows(&title, &rows, crate::text::columns())
    );
    Ok(ExitCode::SUCCESS)
}

/// `umpio proxy login`: the user and the password's ref of the proxy's Basic login, asked for
/// on a terminal where not given.
pub fn login(username: Option<String>, password: Option<String>) -> Result<ExitCode> {
    use crate::prompt::Ask;
    let paths = Paths::get()?;
    let mut global = config::load_global(&paths)?;
    let baseline = crate::baseline::load()?;
    let current = global.proxy.as_ref().and_then(|p| p.login.clone());
    let ask = crate::prompt::interactive();
    let username = match username {
        Some(u) => u,
        None if ask => {
            let mut q = inquire::Text::new("Your user name at the company proxy:");
            if let Some(c) = &current {
                q = q.with_default(&c.username);
            }
            match q.ask()? {
                Some(u) => u,
                None => {
                    println!("unchanged");
                    return Ok(ExitCode::SUCCESS);
                }
            }
        }
        None => bail!("no terminal to ask the user name on: {SCRIPTED_LOGIN}"),
    };
    let username = crate::compile::check_username(&username)?;
    let password = match password {
        Some(r) => {
            crate::secrets::check_ref(&r)
                .map_err(|e| anyhow!("--password: {e}; {SCRIPTED_LOGIN}"))?;
            r
        }
        None if ask => match ask_password(&global, &username, current.as_ref())? {
            Some(r) => r,
            None => {
                println!("unchanged");
                return Ok(ExitCode::SUCCESS);
            }
        },
        None => bail!("no terminal to ask where the password is kept: {SCRIPTED_LOGIN}"),
    };
    let proxy = global.proxy.get_or_insert_with(Proxy::default);
    proxy.login = Some(ProxyLogin {
        username: username.clone(),
        password: password.clone(),
    });
    let route = crate::compile::proxy_route(baseline.proxy.as_ref(), Some(proxy), &mut Vec::new())?;
    config::save_global(&paths, &global)?;
    let applies = match route {
        Some(_) => apply(paths, global),
        None => "once a proxy is set (`umpio proxy set <url>`)".into(),
    };
    let rows = vec![
        ("user", display(&username)),
        ("password", crate::wizard::shown_ref(&password)),
        ("applies", applies),
        ("change it", "umpio proxy login".into()),
    ];
    block!(
        "{}",
        crate::prompt::rows("company proxy login", &rows, crate::text::columns())
    );
    Ok(ExitCode::SUCCESS)
}

/// Where the password of `username`'s login is kept, as the other secrets are asked for;
/// `None` on Esc.
fn ask_password(
    global: &GlobalConfig,
    username: &str,
    current: Option<&ProxyLogin>,
) -> Result<Option<String>> {
    use crate::wizard::{Secret, SecretAsk, Step};
    let acct = format!("proxy.{username}");
    let title = format!("{} company proxy ({username})", shared::identity::NAME);
    let help = crate::prompt::menu_help("unchanged");
    let ask = SecretAsk {
        label: "password for the company proxy",
        acct: &acct,
        title: &title,
        later: false,
        known: &[],
        current: current
            .filter(|c| c.username == username)
            .map(|c| c.password.as_str()),
        help: &help,
        kind: None,
        how: None,
        shape: None,
    };
    Ok(match crate::wizard::secret(&ask, global)? {
        Step::Got(Secret::Ref(r)) => Some(r),
        _ => None,
    })
}

/// `umpio proxy off`: config.toml's `[proxy]` gone, its login kept unless `login`.
pub fn off(login: bool) -> Result<ExitCode> {
    let paths = Paths::get()?;
    let mut global = config::load_global(&paths)?;
    let baseline = crate::baseline::load()?;
    let Some(own) = global.proxy.take() else {
        out!("config.toml names no company proxy; nothing changed");
        return Ok(ExitCode::SUCCESS);
    };
    let kept = own.login.filter(|_| !login);
    global.proxy = kept.clone().map(|l| Proxy {
        login: Some(l),
        ..Default::default()
    });
    let route = crate::compile::proxy_route(baseline.proxy.as_ref(), None, &mut Vec::new())?;
    config::save_global(&paths, &global)?;
    let mut rows = vec![(
        "proxy",
        match &route {
            Some(p) => format!("{}, the organization baseline's", p.authority()),
            None => "none: envs reach their upstreams directly".into(),
        },
    )];
    rows.push((
        "login",
        match (&kept, &route) {
            (Some(l), Some(_)) => display(&l.username),
            (Some(l), None) => format!(
                "{}, kept for when a proxy is set (`umpio proxy off --login` removes it)",
                display(&l.username)
            ),
            (None, _) => "none".into(),
        },
    ));
    rows.push(("applies", apply(paths, global)));
    rows.push(("change it", "umpio proxy set <url>".into()));
    block!(
        "{}",
        crate::prompt::rows("company proxy", &rows, crate::text::columns())
    );
    Ok(ExitCode::SUCCESS)
}

/// The baseline's proxy as `host:port`, if it sets one.
fn required(baseline: &Baseline) -> Result<Option<String>> {
    let route = crate::compile::proxy_route(baseline.proxy.as_ref(), None, &mut Vec::new())?;
    Ok(route.map(|p| p.authority()))
}

/// `umpio proxy`'s title and rows: the route envs take, its login, and what of config.toml's
/// the baseline leaves out.
fn described(
    global: &GlobalConfig,
    baseline: &Baseline,
) -> Result<(String, Vec<(&'static str, String)>)> {
    let own = global.proxy.as_ref();
    let mut left_out = Vec::new();
    let route = crate::compile::proxy_route(baseline.proxy.as_ref(), own, &mut left_out)?;
    let login = own.and_then(|p| p.login.as_ref());
    let Some(p) = route else {
        let mut rows = vec![(
            "proxy",
            "none: envs reach their upstreams directly".to_string(),
        )];
        if let Some(l) = login {
            rows.push((
                "login",
                format!("{}, kept for when a proxy is set", display(&l.username)),
            ));
        }
        rows.push(("change it", "umpio proxy set <url>".into()));
        return Ok(("company proxy".into(), rows));
    };
    let from = match (&baseline.path, &baseline.proxy) {
        (Some(path), Some(_)) => format!("the organization baseline, {}", path.display()),
        _ => "config.toml".into(),
    };
    let mut rows = vec![
        ("proxy", format!("{} ({from})", p.authority())),
        (
            "goes direct",
            listed(&p.no_proxy, "this machine and private addresses"),
        ),
        ("private via it", listed(&p.private_via_proxy, "none")),
        ("dialed", asked_for(&p).into()),
        (
            "login",
            match login {
                Some(l) => format!(
                    "{}, its password {}",
                    display(&l.username),
                    crate::secrets::shown_ref(&l.password)
                ),
                None => "none".into(),
            },
        ),
    ];
    rows.extend(left_out.into_iter().map(|l| ("left out", l)));
    rows.push((
        "change it",
        if baseline.proxy.is_some() {
            "umpio proxy login; the rest is the organization baseline's".into()
        } else {
            "umpio proxy set <url>, umpio proxy login, umpio proxy off".into()
        },
    ));
    Ok(("company proxy".into(), rows))
}

/// What goes direct beside `entries`, or `none` said otherwise.
fn listed(entries: &[String], none: &str) -> String {
    if entries.is_empty() {
        none.to_string()
    } else if none == "none" {
        entries.join(", ")
    } else {
        format!("{}, {none}", entries.join(", "))
    }
}

/// How the gate names a target to the proxy.
fn asked_for(p: &UpstreamProxy) -> &'static str {
    if p.by_address {
        "by the address the gate checked"
    } else {
        "by name, which the proxy resolves; where it resolves here too, the gate refuses a \
         private answer first"
    }
}

/// Apply config.toml as it is now to every env whose gate runs; when the change takes, for
/// people. An env that fails keeps its policy until its next `up`, which the warning names.
fn apply(paths: Paths, global: GlobalConfig) -> String {
    const LATER: &str = "as each env starts";
    let Ok(rt) = crate::runtime::Runtime::from_config(&global) else {
        return LATER.into();
    };
    let ctx = Ctx::new(paths, global, rt);
    let envs = config::list_envs(&ctx.paths).unwrap_or_default();
    if envs.is_empty() {
        return LATER.into();
    }
    let Ok(states) = ctx.rt.states() else {
        return LATER.into();
    };
    let mut now = Vec::new();
    for env in envs
        .iter()
        .filter(|e| states.running(&crate::names::gate(e)))
    {
        match crate::sync::reapply(&ctx, env) {
            Ok(Some(_)) => now.push(format!("`{env}`")),
            Ok(None) => {}
            Err(e) => crate::progress::warn(&format!(
                "`{env}` keeps the proxy it had ({e:#}); `umpio up -e {env}` applies it"
            )),
        }
    }
    if now.is_empty() {
        LATER.into()
    } else {
        format!("now in {}, and in other envs as they start", now.join(", "))
    }
}
