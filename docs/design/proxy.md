# Egress through a company proxy

A design note: what was decided and checked on 2026-12-18, and what is still open. Steps 1
to 4 of [the first release](#the-first-release) are built on this branch.
The marks say where a claim comes from: [V] read in this repo, [W] from the web, [I]
inferred and still to check.

Many companies let nothing out but their HTTP proxy. There, the gate reaches no upstream: it
resolves each name with the system's resolver and connects to the address, so every allowed
request fails, and so do the vault's token mints [V `gate/src/upstream.rs`,
`vault/src/upstream.rs`]. A developer in such a company can't use umpio at all.

## The plan

- **The gate dials through the proxy, and the sandbox doesn't change.** The dev container's
  proxy variables keep pointing at the gate, and the policy, credentials, guards and events
  stay where they are. Only the last step changes: in place of connecting to the address it
  vetted, the gate asks the company proxy for a tunnel (`CONNECT host:port`) and speaks TLS to
  the upstream inside it, so the proxy sees the name and the port and, unless it inspects TLS,
  nothing more. Plain HTTP goes as an absolute-form request, because most proxies allow
  CONNECT only to port 443.
- **The proxy is the machine's, set in config.toml or the organization baseline.** The network
  belongs to this machine, not to an env, so one `[proxy]` table holds the proxy's URL, the
  hosts that go direct (`no_proxy`), the private targets that go through it
  (`private_via_proxy`) and the secret ref of a login. The baseline may hold the same table,
  and then it is a requirement like the rest of that file
  ([below](#the-organization-baseline-sets-the-proxy)). A `umpio.toml` never names one,
  because a proxy a repo chose would see every host the env reaches.
- **This machine, `allow_private` targets and `no_proxy` hosts go direct,** except a private
  target the company reaches only through the proxy
  ([below](#an-intranet-reached-only-through-the-proxy)); everything else goes through the
  proxy or fails. The gate never falls back to a direct dial when the proxy
  refuses, so it never routes around a decision of the company's.
- **Setup finds the proxy and asks.** It reads the proxy variables, macOS's `scutil --proxy`
  and Windows's Internet Settings, shows what it found and writes it only on a yes; under a
  baseline proxy it asks nothing and says which proxy the baseline set. When it finds a PAC
  file, or the proxy answers 407 asking for NTLM or Negotiate, it names px
  ([below](#pac-files-go-through-px)). Doctor says when the system's proxy and umpio's differ.
- **A login stays in the vault.** The gate speaks no login (the proxy trusts the address or the
  VPN) and Basic. The password is a secret ref, resolved into the vault like any credential,
  and the gate fetches it as it fetches an injection. `Proxy-Authorization` goes only on a
  request to the proxy, never upstream and never into an event. NTLM and Kerberos stay out of
  the gate: px, a helper on this machine that speaks them, is then the proxy umpio uses,
  reached as `[servers]` reach this machine.
- **A proxy that inspects TLS** signs every site with the company's CA, which the gate refuses
  as an unknown issuer. config.toml's `cas` already trusts a CA for every host [V
  `cli/src/trust.rs`], so setup offers the CA it finds when a probe through the proxy meets an
  issuer that isn't a public root. The vault's mints need the same CAs.
- **A refusal says whose it was.** A proxy's 403 or 407 reaches the sandbox as the company
  proxy's refusal, without the `sandbox request` hint, since no rule of umpio's would help.
  An allowed request's event says whether it went through the proxy or direct.
- **Image pulls go through the proxy where umpio starts the puller.** `podman machine start`
  copies the proxy variables of its own process into the VM, and removes them when there are
  none [V podman `pkg/machine/proxyenv`], so umpio starts its VM, and runs a local podman's
  pulls, with the company proxy (never its login) as those variables. Docker's daemon and
  Apple's image service pull with settings of their own, which the guide covers. No
  container gets a runtime's proxy variables: Docker's client sets its config's `proxies` in
  every container, on `exec` too, and podman passes its own [V, run on Colima], so umpio sets
  all ten in each container it makes, the dev container's to the gate.

## Every way out

| Path | Today | Behind a proxy |
| --- | --- | --- |
| The gate's upstreams | resolve, vet, dial [V] | CONNECT; absolute form for plain HTTP |
| A tunnel rule (any protocol, any port) | dialed after vetting [V] | CONNECT to its port, which the proxy may refuse but for 443 |
| Git over SSH | port 22, or ssh.github.com:443 with `github_port = 443` [V `cli/src/compile/ssh.rs`] | 22 rarely passes; 443 passes a proxy that doesn't inspect TLS |
| The vault's mints (api.github.com, login.microsoftonline.com) | a direct connect [V] | CONNECT, with the login and the CAs |
| This machine, `allow_private` targets, `no_proxy` hosts | direct | direct, but for the private targets `private_via_proxy` names |
| Image pulls | the runtime | the runtime's own setting |
| gVisor's download in umpio's VM | `curl` in the VM [V `cli/src/machine.rs`] | curl reads the variables podman machine copies in [W] |
| The upgrade check | `curl` here [V `cli/src/upgrade.rs`] | curl already reads the variables |

## Names, addresses and the proxy

This is the hard question. Today the gate resolves a name, refuses a private address unless
an `allow_private` rule allows it, and dials the address it vetted, so a name whose DNS an
attacker controls can't lead the sandbox into your network [V `upstream.rs`, `vet`]. Behind a
proxy, the proxy resolves the name in a CONNECT and dials whatever it finds from where it
stands, your network included. Company resolvers often answer only internal names, so the
gate may not resolve a public name at all.

| | How | Keeps | Loses |
| --- | --- | --- | --- |
| A. CONNECT to the vetted address | resolve here, vet, CONNECT to the address; SNI and Host keep the name | exact vetting | proxies that filter by name refuse an address or file it as uncategorized; public names must resolve here |
| B. Vet here, CONNECT by name | resolve here where the resolver answers, refuse a private answer, then CONNECT by name | a name that points inward in DNS is caught | the proxy may resolve differently (split DNS, a short TTL), so the check is advisory |
| C. Trust the proxy | CONNECT by name, no lookup here | works where no public name resolves | the proxy decides where a name leads |

Decided: B where the resolver answers and C where it doesn't, decided per lookup, and A an
opt-in in `[proxy]` (`by_address`) for a proxy that takes addresses, since only A keeps the
vetting exact. What risk remains lives in a wildcard rule
(`*.example.app`) whose names someone else's DNS controls, while an exact host carries none.
So `rules::risks` gains one line for a wildcard behind a proxy that resolves ("behind your
proxy these names reach whatever they point at, your network included"), which approve, the
UI and the sandbox show alike, and setup says once which of B and C the machine gets.

## The runtimes

- **The runtimes hand the host's proxy to containers.** podman copies its own proxy variables
  into every container it starts (`http_proxy = true` in containers.conf by default), and
  Docker's client does the same from `proxies` in `~/.docker/config.json`, a login in the URL
  included [W, and checked on Colima: `docker run` sets all ten names, and `-e NAME=` clears
  each]. So umpio sets each of those names in every container it starts, empty where the
  container sets none [V `cli/src/runtime.rs`, `env_args`], and the gate and the vault take
  their proxy only from what umpio gives them, using no HTTP client that reads the variables.
- **podman machine** copies the proxy variables of the process that starts it into the VM, for
  its own pulls, and removes them when none are set. A change needs a restart, and a proxy on
  this machine's loopback is reached as `host.containers.internal` [W podman's
  `pkg/machine/proxyenv`, [podman#12739](https://github.com/containers/podman/issues/12739),
  [#22898](https://github.com/containers/podman/issues/22898)]. umpio creates and starts the
  machine with the company proxy as those variables, never its login, and a pull by a local
  podman gets the same [V `cli/src/machine.rs`, `machine_command`].
- **Docker Desktop** pulls through the proxy in its settings (Resources, Proxies), and ignores
  daemon.json's [W].
- **Apple `container`** pulls through its image helper, which reads launchd's environment
  (`launchctl setenv`, then a restart of its services) and, per a report this week, the macOS
  system proxy even where `NO_PROXY` says otherwise [W
  [apple/container#2656](https://github.com/apple/container/issues/2656)].
- **On Apple the gate can't reach a proxy on a VPN.** Its VM's NAT leaves only by the primary
  interface [V CLAUDE.md], so the gate dials such a proxy through `hostdial`, as it dials
  `allow_private` addresses. The vault's VM publishes a dial socket of its own for its mints
  [V `vault/src/main.rs`, `cli/src/env.rs` `start_vault`]. That carries all of the env's
  egress over the watcher's links, which are no bottleneck: on an M4 Pro with Apple's
  `container` 1.7.1 (December 18, 2026, three alternating rounds of 200 MB from Cloudflare),
  the gate got 104 to 118 MB/s through them and 49 to 87 MB/s through the VM's NAT, and curl
  on the Mac 79 to 105 MB/s.

## Testing

Each layer catches what the one before can't, and the cheapest test that fails without a
change goes with it, as everywhere in this repo.

### Rules: unit tests and properties

- **`no_proxy` matching:** an exact host, a leading dot, `*.`, an address, a CIDR, a port.
  curl, Go and Python read these differently, so one meaning is chosen and tested, and a
  seeded property checks that a host `no_proxy` matches never reaches the proxy.
- **The proxy's URL:** `http://` only at first, and a password in the URL is refused, since it
  would sit in config.toml as text; a ref takes its place.
- **Detection** against fixtures taken from real machines: `scutil --proxy` output, the
  registry's `ProxyServer` forms (`host:port`, `http=…;https=…`) and `ProxyOverride`
  (`<local>;*.corp`), and the variables. The registry's run in the Windows CI that already
  runs the `cli` and `shared` tests.
- **`cli/src/compile/props.rs`:** its model learns the proxy, so each target is proxied
  unless it is this machine, an `allow_private` target or a `no_proxy` host.
- **The gate:** a seeded property in the style of `gate/src/screen_props.rs`, where for
  generated requests `Proxy-Authorization` appears only on the request to the proxy, never at
  the upstream, in an event or in a response.

### The gate and the vault against a test proxy: `just it`

A proxy of the `integration` crate's own, a few hundred lines of tokio, run as a thread like
wiremock, so `just it` keeps needing no runtime and runs on macOS. It takes CONNECT and the
absolute form, logs every target, asks for Basic auth with a 407, refuses ports as squid does
by default (CONNECT only to 443), and in a MITM mode signs with a test CA (rcgen, already
used there) to play an inspecting proxy. It has a name map of its own, so a name can resolve
at the proxy and not in the gate (left out of `UMPIO_TEST_RESOLVE`), as split DNS does.

| Case | What it shows |
| --- | --- |
| An allowed HTTPS request | wiremock has it, the proxy logged `CONNECT name:443`, the event says proxy |
| A denied request | nothing in the proxy's log: the policy runs before the dial |
| A `no_proxy` host, this machine, an `allow_private` target | direct, and the proxy's log stays empty |
| Plain HTTP | the absolute form in the log, and no injected credential on it |
| A tunnel rule to port 22 the proxy refuses | the answer names the company proxy, without the `sandbox request` hint, and no direct dial follows |
| Basic auth | a 407 without the login; with it the request passes, and the header is absent at wiremock, in events and in the gate's stderr |
| An inspecting proxy | an unknown issuer, naming `cas`; it passes with the test CA in `upstream_cas` |
| A name only the proxy resolves | CONNECT by name (C) |
| A name that resolves here to a private address | refused before any CONNECT (B) |
| The vault's GitHub App mint | through the proxy, against wiremock |
| The proxy down | a 502 naming the proxy |
| A pooled connection | one dialed through the proxy for one host isn't taken for another |

### The CLI on a stub runtime: `cli/tests/cli.rs`

Setup with `HTTPS_PROXY` set, and again with a fake `scutil` first on `PATH`: the question,
config.toml written only on a yes, the summary line, and without a terminal the scripted
form. Doctor's proxy lines fit 80 columns. The keys join the TOML blocks of
docs/configuration.md, so `doc_tests` loads them.

### A real env behind a proxy: `just e2e` and `just proxy-lab`

The e2e test's proxy is its own, on this machine (`cli/tests/proxy.rs`), so the test runs on
every runtime with no test hook in umpio. It plays squid's defaults: a Basic login, no tunnel
to port 22, plain HTTP in the absolute form, and TLS ended with a CA of its own for one name.
From inside an env, the test checks the following:

- plain HTTP and a tunnel by name to hosts only the proxy knows work, and the login reaches
  the proxy only, never the server or the env;
- a denied request gets umpio's 403, and the proxy logs nothing of it;
- the proxy's refusal of a tunnel to port 22 is named in the gate's log;
- the inspecting proxy is refused, naming `cas`, until config.toml's `cas` holds its CA;
- every event of a request that passed says `via` proxy.

A direct dial still works in that test, so it can't show that nothing leaks. `just it` covers
the route at the gate instead: a denied request reaches no proxy, and only `no_proxy` hosts,
this machine and private targets go direct. Making the env's egress network internal for a test needs a hook in a release's code
and has no counterpart on Apple, so it is left out.

`just proxy-lab` runs squid (Basic login, its access log) or mitmproxy (its CA put in
config.toml's `cas`) in the runtime, on this machine's port, with an env of the `umpio-dev`
instance under a throwaway `UMPIO_HOME`, and a shell in it. NTLM and Kerberos stay out of
these tests, and get a check on a real company network, through px, before the release.

## Decided, and why

### The organization baseline sets the proxy

The baseline is the file whoever manages the machine writes, in a folder you can't write
without admin rights, and today it only restricts (`any_host`, `tunnels`, `gvisor`): no env
file, `umpio.toml`, request or approval loosens it [V `cli/src/baseline.rs`].

| Option | What it means | For | Against |
| --- | --- | --- | --- |
| config.toml only | each developer's setup finds the proxy and writes it | nothing new in the baseline | every developer sets it up, and one who skips setup gets envs whose every request fails |
| The baseline as a default | the baseline names the proxy and config.toml may replace it | no setup on a managed machine | the file gets a second meaning beside "restricts" |
| The baseline as a requirement | the baseline names the proxy and its `no_proxy`; `compile` leaves config.toml's out, each with its line in `left_out` | no setup, and the file keeps its one meaning; a laptop off the VPN still goes through the proxy where the company wants that | a developer can't work around a wrong baseline, so its `no_proxy` must be complete |

Decided: the baseline as a requirement, with `cas` beside it, both in the first release. On a
company network the network itself already forces the proxy, so what the baseline adds is
distribution, and a requirement keeps the file's one meaning. Under a baseline proxy,
config.toml keeps what never loosens it: its `login` (a person's, which the baseline can't
hold), more `private_via_proxy` targets (more through the proxy) and `by_address` turned on
(exact vetting). Its `url` and `no_proxy`, and `by_address` turned off, are left out, each
with its line. Companies that inspect TLS with an agent on the laptop instead of a proxy
(Zscaler, Netskope) need only the CA, which `cas` in the baseline gives them.

### PAC files go through px

A PAC file is JavaScript (`FindProxyForURL(url, host)`) returning a proxy list per URL. Most
send internal domains direct and the rest to a proxy, and some decide by the machine's own
address (`myIpAddress`, on or off the VPN) or by resolving the host (`isInNet`,
`dnsResolve`).

| Option | What it means | For | Against |
| --- | --- | --- | --- |
| In the gate, per request | a JavaScript engine in the gate | an exact answer per host | company code run in the boundary on hosts the sandbox names; and the gate's `myIpAddress` and `dnsResolve` see its VM, not your machine, so the answers are wrong exactly where they matter |
| In the CLI, at setup, `up` and doctor | an engine in the CLI only (boa or rquickjs [I]); setup offers the proxy the PAC gives a public host, `compile` asks it for each exact host of the policy and sends the ones it calls DIRECT direct, doctor says when its answers changed | asked from this machine's view, no JavaScript in the gate | wildcards and requests get the default proxy; a PAC that answers by location is stale until the next `up` |
| A helper on this machine (px) | px evaluates the PAC per request and umpio uses px as its proxy | exact; px also speaks NTLM and Kerberos with the password in the keychain [W] | one more program to install and keep running |
| Not at all | setup finds a PAC, says so and asks for the proxy | nothing to build | you have to know what the PAC says |

Decided: px. Setup names it when it finds a PAC or a 407 asking for NTLM or Negotiate, and
the guide covers px for all three. px answers each request exactly, from this machine's view,
which no evaluation in umpio matches, and it is the helper NTLM and Kerberos need anyway.
Evaluation never goes in the gate. umpio never discovers a PAC by WPAD, which anyone on the
LAN can answer.

### An intranet reached only through the proxy

Today an intranet host needs an `allow_private` rule, and the gate dials it directly (on
Apple from the Mac, through `hostdial`). Some companies send internal hosts through the proxy
too, because the laptop's network reaches only the proxy or an internal app sits behind it.

| Option | What it means | For | Against |
| --- | --- | --- | --- |
| The rule says it | a rule key such as `via = "proxy"` | per host, beside the grant | routing in the policy, which requests and approvals write, so the sandbox could pick its own route |
| `[proxy]` says it | a list in `no_proxy`'s syntax (say `private_via_proxy`) of private targets that go through the proxy; the rule still grants the access | the rule grants, the machine routes; one precedence: a public target goes through the proxy unless `no_proxy` names it, a private one direct unless this list names it | one more list to keep |
| Direct, then the proxy | try one, fall back to the other | no setting | every new connection to an unroutable address waits for its timeout, and one host with two paths is hard to read in events |
| Follow the PAC | its answer per exact host decides | no list to keep | only with PAC evaluation in the CLI, and wildcards fall back to the default |

Decided: `[proxy]` says it, as `private_via_proxy`. Where `no_proxy` names a target too, by
its name or an address, it goes direct: `no_proxy` means never through the proxy, and the gate
checks it by name before any lookup. A private target through the proxy adds no
risk line: the gate can't check the address the proxy picks, but the rule already allowed
that host's address to be private. On Apple such a target needs no `hostdial`; only the proxy
does.

## Settled now, because changing it later would break

Each of these changes what an existing file or an event reader means if it changes after a
release, so the first release fixes it:

- The `[proxy]` table, one type for config.toml and the baseline: `url`, `no_proxy`,
  `private_via_proxy`, `by_address` and `login`.
- `no_proxy`'s matching, one meaning, documented, and its precedence over
  `private_via_proxy`.
- The route: this machine and `allow_private` targets direct unless `private_via_proxy` names
  them, other targets through the proxy unless `no_proxy` names them, and no fallback to a
  direct dial.
- The lookup: B where the resolver answers, C where it doesn't, A with `by_address`.
- What config.toml may still set under a baseline proxy.
- The events' field for the route (`via`, `proxy` or `direct`).

## The first release

All of it, on every runtime, built in this order:

1. The gate and the vault through an HTTP proxy with no login or Basic: A, B and C,
   `no_proxy` and `private_via_proxy`, events and refusals, with the unit, `just it` and CLI
   tests.
2. The baseline's `[proxy]` and `cas`.
3. Setup's detection, its `cas` offer and its px line; a `proxy` command, which shows the proxy
   and where it comes from, and sets it (`set <url>`, with `--no-proxy`,
   `--private-via-proxy` and `--by-address`), its login (`login`, which asks for the password
   and keeps it as other secrets are kept) or none (`off`), as the gate's and `compile`'s
   errors already say; doctor's checks; the guides for each runtime's pulls and for px (PAC,
   NTLM, Kerberos).
4. Apple through `hostdial`, the vault's mints there included, measured; `just e2e` with a
   proxy of the test's own, and `just proxy-lab` with squid and mitmproxy.

Left for when someone needs them, since each is a new key or a new URL scheme that leaves
every existing file meaning what it did: HTTPS and SOCKS proxies, a failover list of proxies,
and PAC evaluation in the CLI.

## Open

- Does the UI's egress view show the events' route?
