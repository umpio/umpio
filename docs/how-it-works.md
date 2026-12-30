# How it works

The [README](../README.md) is the overview, and the [guides](guides/README.md) go step by step.

```mermaid
%%{init: {"layout": "dagre", "theme": "base", "fontFamily": "Inter, system-ui, sans-serif", "flowchart": {"htmlLabels": false, "padding": 16, "wrappingWidth": 240}, "themeVariables": {"fontFamily": "Inter, system-ui, sans-serif", "fontSize": "14px", "background": "#f0f0f0", "mainBkg": "#ffffff", "primaryColor": "#ffffff", "primaryTextColor": "#525252", "primaryBorderColor": "#d3d3d3", "secondaryColor": "#fbfbfb", "secondaryTextColor": "#525252", "secondaryBorderColor": "#d3d3d3", "tertiaryColor": "#fbfbfb", "tertiaryTextColor": "#525252", "tertiaryBorderColor": "#d3d3d3", "textColor": "#525252", "titleColor": "#525252", "lineColor": "#767676", "nodeBorder": "#d3d3d3", "nodeTextColor": "#525252", "clusterBkg": "#fbfbfb", "clusterBorder": "#d3d3d3", "edgeLabelBackground": "#f0f0f0", "noteBkgColor": "#ffedcf", "noteTextColor": "#1a1a1a", "noteBorderColor": "#ffedcf"}}}%%
flowchart TB
  subgraph umpio[" "]
    direction TB
    subgraph host["your machine (trusted)"]
      editor("editor and browser")
      cli("umpio CLI and UI<br/>secrets: 1Password,<br/>keyring, OpenBao")
    end
    subgraph vm["umpio's VM with podman (no host folders)"]
      subgraph env["one env per project"]
        dev("dev container<br/>no route out<br/>tools, deps, agents")
        gate("gate<br/>policy, inspection<br/>adds credentials")
      end
      vault("vault<br/>secrets in<br/>memory only")
    end
    net("allowed hosts<br/>registries, APIs,<br/>your repo")
  end

  editor -- "SSH and ports<br/>over exec" --> dev
  cli -. "secrets<br/>via stdin" .-> vault
  cli -- "policy and events" --> gate
  dev -- "every request" --> gate
  vault -. "credentials" .-> gate
  gate -- "allowed only" --> net

  classDef halo-accent fill:#f78f08,stroke:#f78f08,color:#1a1a1a
  classDef canvas fill:#f0f0f0,stroke:#f0f0f0
  class gate halo-accent
  class umpio canvas
```

- **A sandbox per project.** The env gets a copy of the project, or the folder itself if you
  mount it (`--mount`), and any folder you share. The home folder, SSH keys and other
  repositories stay on your machine.
- **Your tokens stay outside the sandbox.** umpio keeps them in the vault, the gate adds them
  to allowed requests, and code inside gets placeholders. A git token goes only to the
  repositories you named, but a GitHub token that isn't an App's reaches whatever it can
  through GraphQL. A secret does get inside in three ways: as a variable the code reads,
  through an agent logged in inside (the default for an agent added without a terminal), or
  as what a cloud identity reads.
- **Default deny.** The sandbox has no route out. HTTP(S) leaves only through the env's gate,
  which applies rules per host, method and path and enforces read-only access. A new env can
  read Debian's mirrors, GitHub, GitHub's release downloads and toolchain servers, which are
  its default presets. Tunnels you grant and git over SSH pass uninspected.
- **You see every attempt.** The UI and `umpio egress` show each host the sandbox tried,
  whether it was allowed, blocked or only looked up, and a scoped allow takes one click.
- **Agents ask instead of guessing.** [Agents](agents.md) get a briefing and an MCP server,
  through which they read the policy and ask you for access.

[SECURITY.md](../SECURITY.md) has the threat model, which says what holds and what doesn't.

## The gate and the vault

Each env's gate is its dev container's only route, resolver and proxy. The gate reads HTTP/1.1,
HTTP/2 and gRPC alike, with or without TLS, using the env's own CA, which `umpio up` renews 60
days before its two years end. The gate takes `host.docker.internal`, the sandbox's name for
your machine, from the runtime (podman's and Docker's hosts files, Apple's gateway) and never
from DNS.

The dev container has no network card on any runtime. Its one interface is a tun device, whose
packets go over a unix socket to the gate's own tun device. With podman and Docker, the gate's
socket is in the env's `link` volume, which the dev container mounts read-only. The gate is
169.254.1.1 and the dev container is 169.254.1.2, and the gate takes from the link only IPv4
packets from that address. A dev container made by an older umpio stays on the env's own
network until `umpio up --recreate`.

Behind a company proxy, the gate and the vault dial through it, with a tunnel (`CONNECT`) for
HTTPS and other TCP and the absolute form for plain HTTP. Your machine, private addresses and
what `no_proxy` names go direct ([company proxy](configuration.md#company-proxy)).

Each install has one vault, which holds the secrets in memory after umpio pipes them in over
`exec` stdin. With podman and Docker, each gate mounts only its env's folder of the vault's
socket volume and asks the vault over the socket in that folder.

## The background watcher

The watcher is one process per install that runs between commands. `umpio up`, `umpio down`,
`umpio ui` and the commands that work in an env start it, and it exits once nothing is left to
watch. `umpio logs watcher` shows its log.

While it runs, the watcher does these jobs:

- Forwards the ports that envs listen on ([ports](#ports)).
- Relays [shares](guides/shares.md), joining `sandbox live-watch` in the source to
  `sandbox live-apply` in the receiver over `exec`, within the credit the receiver returns.
- Serves [mounted folders](guides/shares.md#a-folder-mounted).
- Keeps the event store that `umpio ui` reads, and posts
  [notifications](configuration.md#notifications).
- Stops idle envs (`idle_stop`) and umpio's VM, and pulls an env set to pull on stop if that
  env stopped unseen.
- Reads a credential again when an upstream refuses it and its source needs no one at the
  machine, at most every 10 minutes, and reads Azure CLI tokens again before they expire.
- Carries each env's network on Apple's `container` ([below](#apples-container)).

## Ports

When a server in an env listens on a port from 1024 up, umpio forwards that port to the same
port on localhost on your machine for as long as the server listens. The forward goes through
`sandbox relay` over `exec`, so a server bound to localhost inside the env works too. A port
already in use on your machine is skipped, and `umpio forward 8080:5173` maps a port to a
different local one. An env forwards at most 256 ports, 64 of them from 32768 up, and never
the UI's ports, 47878 and 47879. `auto_forward = false` turns forwarding off.

## Platforms

| host                                  | runtimes                                 | boundary                                                                                                            |
| ------------------------------------- | ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| macOS                                 | podman, Docker Desktop, OrbStack, Colima | podman: umpio's VM (no folders of yours), gVisor. Docker: its VM (shares your folders), plain containers until 0.10 |
| macOS 26 (Apple silicon)              | Apple's `container`                      | a VM per container ([below](#apples-container))                                                                     |
| Windows (not yet verified end to end) | podman (Hyper-V or WSL2), Docker Desktop | as on macOS; WSL2's kernel is your other WSL distros', so prefer Hyper-V                                            |
| Linux                                 | rootless podman, Docker                  | no VM. podman: gVisor once `runsc` is installed. Docker: Sysbox, or plain until 0.10                                |

Docker runs envs under [Sysbox](https://github.com/nestybox/sysbox), which gives each container
a user namespace of its own. Envs still run on a Docker without it until 0.10
([Docker without Sysbox](guides/docker.md#docker-without-sysbox)).

With podman, dev containers run on [gVisor](https://gvisor.dev), a user-space kernel, which
costs time wherever a tool touches many files. These are the times for a Rust + Vite monorepo
in the podman VM with 6 CPUs:

| step                                       | gVisor | container |
| ------------------------------------------ | ------ | --------- |
| `yarn install`                             | 4.6 s  | 3.1 s     |
| `vite build`                               | 2.9 s  | 2.0 s     |
| `cargo build` (debug, after `cargo clean`) | 36 s   | 21 s      |

gVisor is the default, and the right choice for anything that runs code you haven't read: new
dependencies, unfamiliar repos, agents in yolo mode. `isolation = "container"` suits an env
used all day for native builds, but such a container shares the VM's kernel, so an exploit
from inside reaches the VM ([SECURITY.md](../SECURITY.md#isolation)).

Under WSL2, umpio turns off the drives, Windows programs and GPU that WSL gives its VM. Podman
on macOS runs one VM at a time, so umpio's VM replaces your default podman machine while it
runs, and `umpio up` asks first.

### Apple's `container`

On Apple's `container`, every container is a VM of its own, so `isolation` has nothing to
choose. Two VMs can't share a socket, so the watcher joins the dev VM's published tun socket to
the gate's. Without the watcher, the env is cut off. The dev VM gets none of Apple's networks
either, because Apple's host-only networks reach every service on the Mac.

The gate is alone on the env's NAT network, which is in 10.212.0.0/16 (the vault's network is
10.212.0.0/24). The gate reaches the vault through a socket that the watcher joins to the
vault's. macOS's NAT never sends a VM's traffic onto a VPN, so connections under a
private-access rule go to the watcher and leave from the Mac, following its VPN. So do the
gate's and the vault's connections to a company proxy on a private address.

## Limits

- Apart from HTTP(S), only traffic under tunnel rules and git over SSH leaves an env, so run
  databases inside the env. Open egress covers HTTP(S) only.
- Docker inside an env ([guide](guides/docker.md)) runs images for the env's architecture only,
  and its images fill the disk that the envs share.
- An install has at most 127 envs, stopped ones included, because each env takes a subnet and
  an ID range.
- umpio's podman VM has a disk of up to 100 GB that grows but doesn't shrink, and a full disk
  stops every env. On Apple's `container`, images and volumes are files on the Mac's disk.
  `umpio doctor` shows how full the disk is, and `umpio prune` gives back the space that
  superseded images take.
- On Apple's `container`, egress history shows only while the gate runs, and refilling the
  tools volume stops the dev container briefly.

| what                                                        | limit                                                   |
| ----------------------------------------------------------- | ------------------------------------------------------- |
| connections per env                                         | 1024                                                    |
| streams per HTTP/2 connection                               | 100, each with 64 KiB of headers and of unread response |
| a response that hasn't started                              | 10 minutes after the request                            |
| a response that sends nothing                               | 5 minutes                                               |
| a tunnel or websocket without traffic                       | 1 hour                                                  |
| a gRPC call, to start and between messages                  | 1 hour                                                  |
| a host whose rule sets `idle` (`--idle 2h`, for long polls) | that long instead, at most 24h                          |
| a [model server](guides/model-servers.md)                   | 30 minutes, for a model to load                         |
| a shell in `umpio ui` nobody views, with nothing running    | 30 minutes                                              |
| a terminal attach that hears nothing from this machine      | 30 seconds                                              |
