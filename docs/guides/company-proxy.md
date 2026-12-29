# A company proxy

On a network that lets nothing out but the company's HTTP proxy, umpio's gate and vault reach
the internet through that proxy. Nothing changes inside the env, because its proxy is still
the gate, which applies the env's policy before anything reaches the company proxy. The
[configuration reference](../configuration.md#company-proxy) has every key and how each target
is routed.

## Set the proxy

`umpio setup` reads the proxy this machine uses, from its proxy variables, macOS's network
settings or Windows's Internet Settings, and offers it to every env. You can also set it
yourself, with the hosts that go direct:

```sh
umpio proxy set http://proxy.corp.example:8080 --no-proxy '*.corp.example,10.0.0.0/8'
umpio proxy login
umpio doctor --network
```

`umpio proxy login` is for a proxy that asks for a Basic login. It asks for your user name and
where the password is kept, and the vault holds the password like any credential. Then
`umpio doctor --network` opens a tunnel through the proxy to ghcr.io and says what stands in
the way, such as a login the proxy wants or a certificate the gate would refuse.
`umpio proxy` shows what is set and where it comes from, and `umpio proxy off` sends envs
direct again, keeping your login for a later proxy unless you add `--login`.

On a machine the company manages, the organization baseline may already set the proxy for
every env ([organization baseline](../configuration.md#organization-baseline)). Then
`umpio proxy` names it, and you add only your login.

## A proxy that inspects TLS

Some proxies read TLS, so they sign every site with a CA of the company's, which the gate
refuses until envs trust it. When this machine already trusts that CA, as a company's device
management installs it, `umpio setup` finds it among this machine's roots and offers it to
every env. Otherwise, ask whoever runs the proxy for the CA's file and name it in
`config.toml`:

```toml
cas = ["~/certs/company-root.pem"]   # trusted for every host of every env
```

## NTLM, Kerberos and PAC files, through px

The gate speaks no login but Basic, and umpio doesn't run PAC files. A helper on this machine
can do both: [px](https://github.com/genotrance/px) takes the requests, logs in to the company
proxy as you (NTLM or Kerberos, with the password in the system keyring) and follows the PAC
file. umpio then uses px as its proxy.

```sh
pipx install px-proxy                    # on Windows: winget install genotrance.px
px --username='CORP\jdoe' --password     # once: keeps the password in the keyring
px --proxy=proxy.corp.example:8080       # or --pac=http://wpad.corp.example/proxy.pac
```

For Kerberos on macOS and Linux, px manages the ticket with
`px --kerberos --auth=NEGOTIATE --username=jdoe@CORP.EXAMPLE`. px listens on port 3128 of this
machine, so umpio's proxy is:

```sh
umpio proxy set http://localhost:3128
```

With umpio's VM (podman) and Docker Desktop, envs reach px on `localhost`. On Linux and with
Apple's `container`, envs reach this machine at its address on the containers' network, so px
listens there as well as on `localhost`, where setup and doctor try it
(`--listen=127.0.0.1,<that address>`). Then `--allow` should name only that network, because
px sends every client's requests out as you.

## Image pulls

umpio's images, and the gVisor release umpio installs in its VM, come from the internet too,
and the runtime downloads them through settings of its own:

| Runtime                | Pulls through                                                              |
| ---------------------- | -------------------------------------------------------------------------- |
| umpio's VM (podman)    | the proxy you set for umpio, which umpio passes as it starts the VM        |
| podman on Linux        | the proxy you set for umpio, on each pull                                  |
| Docker Desktop         | Settings → Resources → Proxies                                             |
| Docker Engine on Linux | `proxies` in `/etc/docker/daemon.json`, then a restart of the daemon       |
| Apple's `container`    | the Mac's proxy settings, in System Settings → Network → Details → Proxies |

umpio passes no login to a runtime, so a proxy that asks for one gets px in front of it for
pulls too. umpio's VM takes a changed proxy the next time it starts, which is once no env has
run for a while and the VM has stopped itself.

## Git over SSH

Most proxies tunnel only to port 443, so git over SSH to port 22 fails. For GitHub, set
`github_port = 443` under `[credentials.ssh]`
([credentials](../configuration.md#credentials)), which reaches `ssh.github.com` on port 443.
A proxy that inspects TLS usually refuses SSH on 443 too, and then HTTPS remotes are the way.
