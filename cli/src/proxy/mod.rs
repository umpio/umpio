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

pub mod detect;
pub mod probe;

/// The guide to the company proxy: each runtime's pulls, and px for a PAC file, NTLM or
/// Kerberos.
pub const GUIDE: &str = "https://github.com/umpio/umpio/blob/main/docs/guides/company-proxy.md";

/// Setup's proxy step: the baseline's named, config.toml's kept, or the one this machine uses
/// offered and written on a yes (never under `yes` or without a terminal, which print the
/// command instead). Written at once, as the runtime's start and pulls read config.toml. The
/// summary's row.
pub fn setup_step(
    yes: bool,
    paths: &Paths,
    global: &mut GlobalConfig,
    baseline: &Baseline,
) -> Result<Option<String>> {
    let system = crate::progress::wait("looking for this machine's proxy", detect::system);
    if let Some(pac) = &system.pac {
        println!();
        out_text!(
            "{}",
            crate::text::wrap(&pac_line(pac), "", crate::text::columns())
        );
    }
    if let Some(at) = required(baseline)? {
        return Ok(Some(format!("{at}, the organization baseline's")));
    }
    if let Some(url) = global.proxy.as_ref().and_then(|p| p.url.clone()) {
        if let Some(line) = system.proxy.as_ref().and_then(|f| differs(f, Some(&url))) {
            println!();
            out_text!("{}", crate::text::wrap(&line, "", crate::text::columns()));
        }
        return Ok(Some(format!(
            "{}; umpio proxy changes it",
            authority_of(&url)
        )));
    }
    let Some(found) = system.proxy else {
        return Ok(None);
    };
    if yes || !crate::prompt::interactive() {
        println!();
        out_text!(
            "{}",
            crate::text::wrap(&unasked_line(&found), "", crate::text::columns())
        );
        return Ok(None);
    }
    let direct = if found.no_proxy.is_empty() {
        String::new()
    } else {
        format!(", and direct to {}", display(&found.no_proxy.join(", ")))
    };
    let line = format!(
        "This machine sends its traffic through the proxy {} ({}){direct}. Where the network \
         lets nothing else out, envs reach nothing without it; through it, the gate and the vault \
         dial the proxy, and the sandbox doesn't change.",
        display(&found.url),
        found.from
    );
    println!();
    out_text!("{}", crate::text::wrap(&line, "", crate::text::columns()));
    let picked = crate::wizard::ask_menu(crate::wizard::Question {
        text: "Send envs through it?".into(),
        rows: vec![
            (
                true,
                "Through it".into(),
                "as this machine's own traffic goes".into(),
            ),
            (
                false,
                "Not now".into(),
                "envs dial directly; `umpio proxy set` changes it".into(),
            ),
        ],
        at: 0,
        help: crate::prompt::menu_help("later"),
    })?;
    if picked != Some(true) {
        return Ok(None);
    }
    let login = global.proxy.take().and_then(|p| p.login);
    global.proxy = Some(Proxy {
        url: Some(found.url.clone()),
        no_proxy: found.no_proxy.clone(),
        login,
        ..Default::default()
    });
    let mut saved = config::load_global(paths)?;
    saved.proxy.clone_from(&global.proxy);
    config::save_global(paths, &saved)?;
    if found.had_login {
        out!("its login stays out of config.toml: `umpio proxy login` sets it");
    }
    if resolves_here() == Some(false) {
        out!(
            "public names don't resolve on this machine, so the proxy alone decides where each \
             leads; a rule for a wildcard carries that risk"
        );
    }
    Ok(Some(format!(
        "{}; umpio proxy changes it",
        authority_of(&found.url)
    )))
}

/// Whether the gate took `policy`'s proxy, as its status says: a gate older than the proxy
/// takes the policy and leaves the proxy out. A status that doesn't come says nothing.
fn took(policy: &shared::policy::Policy, status: Result<shared::ctl::GateStatus>) -> bool {
    policy.upstream_proxy.is_none() || !matches!(status, Ok(s) if !s.proxy)
}

/// What setup says of this machine's proxy when it doesn't ask: the command that sends envs
/// through it.
fn unasked_line(found: &detect::Found) -> String {
    let direct = if found.no_proxy.is_empty() {
        String::new()
    } else {
        format!(" --no-proxy {}", found.no_proxy.join(","))
    };
    format!(
        "this machine sends its traffic through the proxy {} ({}): `umpio proxy set {}{}` \
         sends every env through it",
        display(&found.url),
        found.from,
        display(&found.url),
        display(&direct)
    )
}

/// Setup's tunnel through the proxy envs use ([`probe::probe`]): the root of an inspecting
/// proxy's, which this machine trusts and envs don't, offered to every env (written to a file
/// of the CLI's that config.toml's `cas` names, on a yes only), and what else stands in envs'
/// way said. The summary's row, once trusted.
pub fn setup_probe(
    yes: bool,
    paths: &Paths,
    global: &mut GlobalConfig,
    baseline: &Baseline,
) -> Result<Option<String>> {
    use probe::{Inspection, Met};
    let Some(route) = crate::compile::proxy_route(
        baseline.proxy.as_ref(),
        global.proxy.as_ref(),
        &mut Vec::new(),
    )?
    else {
        return Ok(None);
    };
    let at = route.authority();
    let met = crate::progress::wait("trying a tunnel through the company proxy", || {
        probe::probe(&route, global, baseline)
    });
    let say = |line: &str| {
        println!();
        out_text!("{}", crate::text::wrap(line, "", crate::text::columns()));
    };
    let root = match &met {
        Met::Public | Met::Inspected(Inspection { trusted: true, .. }) => return Ok(None),
        Met::Inspected(Inspection {
            root: Some(root), ..
        }) => root,
        _ => {
            say(&probe::said(&at, &met).1);
            return Ok(None);
        }
    };
    if yes || !crate::prompt::interactive() {
        say(&format!(
            "the company proxy {at} inspects TLS, signing with {}, which this machine trusts and \
             envs don't: `umpio setup` on a terminal offers it",
            root.named()
        ));
        return Ok(None);
    }
    let file = paths.config.join("cas").join("proxy.pem");
    let line = format!(
        "The company proxy {at} inspects TLS: it signs every site with {}, which this machine \
         trusts. Envs reach nothing through the proxy until they trust it too; trusted, the gate \
         and every env accept what it signs, for every host.",
        root.named()
    );
    say(&line);
    let picked = crate::wizard::ask_menu(crate::wizard::Question {
        text: "Trust it in every env?".into(),
        rows: vec![
            (
                false,
                "Not now".into(),
                "envs reach nothing through the proxy".into(),
            ),
            (
                true,
                "Trust it".into(),
                format!("in {}", crate::ssh::tilde(&file)),
            ),
        ],
        at: 0,
        help: crate::prompt::menu_help("later"),
    })?;
    if picked != Some(true) {
        return Ok(None);
    }
    std::fs::create_dir_all(file.parent().unwrap_or(&paths.config))?;
    std::fs::write(&file, &root.pem).map_err(|e| anyhow!("write {}: {e}", file.display()))?;
    if !global
        .cas
        .iter()
        .any(|c| crate::workspace::expand(c) == file)
    {
        global.cas.push(file.display().to_string());
    }
    Ok(Some(format!(
        "{}, for every host ({})",
        root.named(),
        crate::ssh::tilde(&file)
    )))
}

/// Doctor's lines: the proxy envs use and where it is set, this machine's own when it differs,
/// and a PAC file. Whether they pass: a `[proxy]` that doesn't compile fails.
pub fn doctor_lines(global: &GlobalConfig, baseline: &Baseline) -> (bool, Vec<String>) {
    let system = detect::system();
    let own = global.proxy.as_ref();
    let mut lines = Vec::new();
    let route = match crate::compile::proxy_route(baseline.proxy.as_ref(), own, &mut Vec::new()) {
        Ok(r) => r,
        Err(e) => return (false, vec![format!("proxy: {e:#}")]),
    };
    let ours = match (&route, &baseline.proxy) {
        (Some(p), Some(_)) => {
            lines.push(format!(
                "proxy: {}, the organization baseline's",
                p.authority()
            ));
            None
        }
        (Some(p), None) => {
            lines.push(format!("proxy: {} (config.toml)", p.authority()));
            own.and_then(|o| o.url.clone())
        }
        (None, _) => {
            lines.push("proxy: none, envs dial directly".into());
            None
        }
    };
    if baseline.proxy.is_none()
        && let Some(line) = system
            .proxy
            .as_ref()
            .and_then(|f| differs(f, ours.as_ref()))
    {
        lines.push(format!("proxy: {line}"));
    }
    if let Some(pac) = &system.pac {
        lines.push(format!("proxy: {}", pac_line(pac)));
    }
    (true, lines)
}

/// The line for this machine's proxy where envs use `ours` and it is another; `None` where
/// they agree.
fn differs(found: &detect::Found, ours: Option<&String>) -> Option<String> {
    let same = |a: &str, b: &str| {
        parse_url(a)
            .ok()
            .is_some_and(|x| parse_url(b).ok() == Some(x))
    };
    match ours {
        Some(url) if same(url, &found.url) => None,
        Some(_) => Some(format!(
            "this machine's own is {} ({}), not the one envs use; `umpio proxy set {}` sends \
             them through it",
            display(&found.url),
            found.from,
            display(&found.url)
        )),
        None => Some(format!(
            "this machine's traffic goes through {} ({}), and envs' doesn't; `umpio setup` \
             offers it",
            display(&found.url),
            found.from
        )),
    }
}

/// The line for a PAC file that picks this machine's proxy.
fn pac_line(pac: &str) -> String {
    format!(
        "this machine picks its proxy with a PAC file ({}), which umpio doesn't run: px, a \
         helper on this machine, runs it and can be the proxy envs use ({GUIDE})",
        display(pac)
    )
}

/// The company proxy envs go through, as config.toml and the baseline set it now; `None`
/// where there is none or a file doesn't load.
pub fn configured() -> Option<UpstreamProxy> {
    let global = config::load_global(&Paths::get().ok()?).ok()?;
    let baseline = crate::baseline::load().ok()?;
    crate::compile::proxy_route(
        baseline.proxy.as_ref(),
        global.proxy.as_ref(),
        &mut Vec::new(),
    )
    .ok()
    .flatten()
}

/// The proxy variables of a runtime's own downloads (umpio's VM's image pulls, a local
/// podman's): the proxy without its login, which only the gate sends, and what goes direct,
/// as curl and Go read them. A helper on this machine is `localhost`, which `podman machine`
/// turns into this machine's name in its VM.
pub fn runtime_vars(route: &UpstreamProxy) -> Vec<(&'static str, String)> {
    let host = if route.host == shared::THIS_MACHINE {
        "localhost"
    } else {
        &route.host
    };
    let url = format!("http://{}", shared::proxy::authority(host, route.port));
    let mut direct: Vec<String> = Vec::new();
    for e in route
        .no_proxy
        .iter()
        .map(|e| {
            e.strip_prefix("*.")
                .map_or_else(|| e.clone(), |d| format!(".{d}"))
        })
        .chain(["localhost", "127.0.0.1", "::1"].map(String::from))
    {
        if !direct.contains(&e) {
            direct.push(e);
        }
    }
    let direct = direct.join(",");
    vec![
        ("HTTP_PROXY", url.clone()),
        ("HTTPS_PROXY", url.clone()),
        ("http_proxy", url.clone()),
        ("https_proxy", url),
        ("NO_PROXY", direct.clone()),
        ("no_proxy", direct),
    ]
}

/// `host:port` of a proxy URL, or the URL where it is none.
fn authority_of(url: &str) -> String {
    parse_url(url).map_or_else(|_| display(url), |(h, p)| shared::proxy::authority(&h, p))
}

/// Whether a public name resolves on this machine, within a few seconds; `None` when the
/// lookup took longer.
fn resolves_here() -> Option<bool> {
    use std::net::ToSocketAddrs;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(
            ("example.com", 443)
                .to_socket_addrs()
                .is_ok_and(|mut a| a.next().is_some()),
        );
    });
    rx.recv_timeout(std::time::Duration::from_secs(3)).ok()
}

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
    rows.push((
        "change it",
        match &route {
            Some(_) => "umpio proxy login; the rest is the organization baseline's".into(),
            None => "umpio proxy set <url>".into(),
        },
    ));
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
            Ok(Some(p)) if !took(&p.compiled.policy, crate::ctl::gate_status(&ctx.rt, env)) => {
                crate::progress::warn(&format!(
                    "`{env}`'s gate is older than the proxy; `umpio up -e {env}` applies it"
                ));
            }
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

#[cfg(test)]
mod tests {
    use super::detect::Found;
    use super::*;

    fn found(no_proxy: &[&str]) -> Found {
        Found {
            from: "HTTPS_PROXY".into(),
            url: "http://proxy.corp.example:8080".into(),
            no_proxy: no_proxy.iter().map(|e| e.to_string()).collect(),
            had_login: false,
        }
    }

    #[test]
    fn a_gate_older_than_the_proxy_didnt_take_it() {
        let status = |proxy| {
            Ok(shared::ctl::GateStatus {
                rules: 1,
                ca_installed: true,
                ca_pem_sha256: None,
                vault_configured: true,
                pending_requests: 0,
                proxy,
            })
        };
        let through = shared::policy::Policy {
            upstream_proxy: Some(UpstreamProxy {
                host: "proxy.corp.example".into(),
                port: 8080,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(!took(&through, status(false)));
        assert!(took(&through, status(true)));
        assert!(took(&through, Err(anyhow!("no answer"))));
        assert!(took(&shared::policy::Policy::default(), status(false)));
    }

    #[test]
    fn setup_without_asking_names_the_command_that_sends_envs_through_the_proxy() {
        assert!(
            unasked_line(&found(&["*.corp.example", "10.0.0.0/8"])).contains(
                "`umpio proxy set http://proxy.corp.example:8080 --no-proxy \
                 *.corp.example,10.0.0.0/8`"
            )
        );
        assert!(
            unasked_line(&found(&[]))
                .contains("`umpio proxy set http://proxy.corp.example:8080` sends every env")
        );
    }

    #[test]
    fn a_runtimes_downloads_get_the_proxy_without_its_login() {
        let route = UpstreamProxy {
            host: shared::THIS_MACHINE.into(),
            port: 3128,
            no_proxy: vec!["*.corp.example".into(), "10.0.0.0/8".into()],
            username: Some("jdoe".into()),
            ..Default::default()
        };
        let vars = runtime_vars(&route);
        let get = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("https_proxy"), Some("http://localhost:3128"));
        assert_eq!(get("HTTP_PROXY"), Some("http://localhost:3128"));
        assert_eq!(
            get("NO_PROXY"),
            Some(".corp.example,10.0.0.0/8,localhost,127.0.0.1,::1")
        );
        assert!(!vars.iter().any(|(_, v)| v.contains("jdoe")));
        let v6 = UpstreamProxy {
            host: "fd00::1".into(),
            port: 8080,
            ..Default::default()
        };
        assert_eq!(runtime_vars(&v6)[0].1, "http://[fd00::1]:8080");
    }

    #[test]
    fn the_same_proxy_written_otherwise_is_no_difference() {
        let f = found(&[]);
        for same in [
            "http://PROXY.corp.example:8080",
            "http://proxy.corp.example:8080/",
        ] {
            assert_eq!(differs(&f, Some(&same.to_string())), None, "{same}");
        }
        let other = differs(&f, Some(&"http://localhost:3128".to_string())).unwrap();
        assert!(other.starts_with("this machine's own is"), "{other}");
        let none = differs(&f, None).unwrap();
        assert!(none.contains("and envs' doesn't"), "{none}");
    }
}
