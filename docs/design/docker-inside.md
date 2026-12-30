# Docker inside an env

A design note: what was decided and measured from 2026-12-15 to 2026-12-29, and what is still
open. The setting (`docker = true`, `umpio docker on -e <env>`, `umpio init --docker`,
`[needs] docker = true`) and the dev container it makes (`env::docker_inside`, refused where it
can't run by `env::docker_refused`, both in `cli/src/env.rs`) are in the tree. So are the
daemon's supervisor, `sandbox dockerd`, and the `runc` wrapper in front of Docker's runc (both
`tools/src/docker.rs`), Docker's binaries in an image of their own (`umpio-docker`), the
`docker-hub` and `ghcr` presets, the baseline's `docker = false`, the guide
([Docker inside an env](../guides/docker.md)) and the end-to-end case `cli/tests/docker.rs`.

Each claim carries where it comes from: **[M]** measured, **[V]** read in this repo's code or
docs, **[W]** read in someone else's docs or issue tracker, **[I]** inferred and not yet
checked. The prototype's scripts and their output stay on the branch `proto/docker-inside`;
the measurements below name them. Everything still marked [I] has an experiment under
[Still to measure](#still-to-measure).

## The plan

- **An env with `docker = true` runs its own Docker daemon inside its dev container.** compose,
  Testcontainers, `docker build` and a devcontainer's docker-in-docker or
  docker-outside-of-docker feature all find `/var/run/docker.sock`, published ports on
  `localhost` and bind mounts of any path the env has, as on a laptop. The prototype ran
  spring-petclinic (84/84), saleor (379/381, the two failures not Docker's) and
  testcontainers-go this way on gVisor, Apple's `container` and Sysbox [M].
- **Nothing inside is trusted, and nothing inside enforces.** dockerd, its runtime wrapper, its
  config and every inner container belong to the sandbox. The boundary stays where it is: the
  env's isolation (gVisor's sentry, Apple's VM, a user namespace of the env's own) and the gate,
  which denied inner containers by name, by address, over plain HTTP and from a
  `--privileged --network host` inner container on every runtime measured [M].
- **It is a setting, off by default.** `umpio docker on -e <env>` and `umpio init --docker`
  turn it on; a `umpio.toml` can only ask (`[needs] docker = true`), and each developer answers;
  the organization baseline can take it away.
- **A Docker env's dev container holds every capability, inside its isolation only.** On gVisor
  it runs on a wrapper of its own with raw and packet sockets; other envs keep their wrapper and
  their dropped capabilities.
- **`docker = true` and `sudo = false` don't go together.** The socket is root in the env.
  `umpio docker on` and `up` say so in one line with `umpio sudo on -e <env>`.
- **Each env has a `docker` volume.** Images, containers, named volumes and the build cache
  live there, past a stop and `umpio up -e <env> --recreate`, on every runtime, and go with
  `umpio rm`. On gVisor that needs release `20261229.0` or later (experiment 6).
- **Docker without a user namespace per container stops being a runtime.** Docker Desktop
  (without Enhanced Container Isolation), OrbStack, Colima and rootful Docker on Linux can run
  a nested daemon only with `--privileged`, which is root in Docker's VM: past the gate, into
  the vault, into the folders that VM shares. The parity rule leaves two choices, no Docker
  inside anywhere or no plain Docker, and the second also removes the one runtime where the
  filesystem claim carried an asterisk (SECURITY.md, "Docker's VM shares your folders") [V].
- **Registries are presets with redirects**, one per registry, read-only. Until private
  registries get a credential kind, `docker login` inside is the developer's choice, a secret
  inside.
- **No emulation.** An image built only for another architecture fails with a line that says
  so, on every runtime.

## How it is put together

|              | podman, gVisor                                                                               | podman, `isolation = "container"`                                                 | Apple's `container`                                    | Docker under Sysbox                       |
| ------------ | -------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- | ------------------------------------------------------ | ----------------------------------------- |
| Runtime      | `umpio-runsc-docker`: umpio's flags, `--network=none`, `--net-raw --allow-packet-socket-write` | crun, the env's ID range, `unmask=/sys/fs/cgroup:/proc/sys`, `container_engine_t` | its VM, `sysctl.net.ipv4.ip_forward=1` as a kernel argument | `sysbox-runc`, Docker's default runtime |
| Capabilities | all, in the sentry                                                                           | all, in the env's user namespace                                                  | all, in the VM                                         | all, in its user namespace                |
| dockerd      | `iptables` off, legacy iptables, umpio's MASQUERADE for its pools                            | defaults, after the env's processes move to a child cgroup                        | defaults, after `/proc/sys` is mounted writable again  | defaults                                  |
| Image store  | overlay2 on the volume                                                                       | overlay2 on the volume                                                            | overlay2 on the volume                                 | overlay2 on the volume                    |
| Kernel seen  | 4.19.0-gvisor, cgroup v1                                                                     | the VM's (7.2), cgroup v2                                                         | 6.18, cgroup v2                                        | the host's                                |

- **Docker comes in its own image, `umpio-docker`**, pulled only where an env has Docker. `up`
  copies it into that env's tools volume (`/opt/umpio/docker`: Docker's static engine, CLI,
  containerd, runc, compose and buildx, and iptables). Every dev image gets the same pinned
  daemon (Docker 29.10.2, Compose 5.8.1 [M]). gVisor's needs change with Docker's version: v28
  added the packet-socket requirement and v29's containerd image store moved where overlayfs
  sits [W].
- **`sandbox dockerd` starts it.** init.sh starts the helper, which holds `/var/run/docker.sock`
  (group: the env user's) and starts dockerd, handing it the socket, at the first connection,
  with what the kernel it finds needs. An env that never uses Docker runs no daemon [M]: a fleet
  of a few dozen envs pays only for those that do. When the env stops, init.sh passes its TERM
  on and dockerd stops its containers first, so a database closes its files [V].
- **`runc` is this binary by that name**, first on dockerd's `PATH`, so BuildKit's executor runs
  it too. It refuses an image for another architecture
  ([Image architecture](#6-image-architecture)) and gives every inner container the env's CA
  ([CA](#the-ca-in-inner-containers)) before Docker's runc runs it.
- **The dev container's spec changes only for a Docker env:** capabilities, the wrapper, the
  `docker` volume, the kernel argument on Apple, and the label `umpio.docker`, so `umpio status`
  names the recreate a change of the setting needs, as for `sudo` [V].
- **dockerd's address pools are umpio's** (`default-address-pools`, `172.16.0.0/12`), outside
  the env and vault subnets [V], and in `NO_PROXY` as a CIDR for the clients that read one.
- **`TESTCONTAINERS_HOST_OVERRIDE=localhost` is set in every Docker env.** Under Sysbox
  Testcontainers sees `/.dockerenv`, takes the bridge gateway for the Docker host, and its HTTP
  waits then go through `HTTP_PROXY` to the gate [M]. The daemon shares the env's network
  namespace on every runtime, so `localhost` is right everywhere.
- **Published ports forward as any port does.** Docker's userland proxy listens in the dev
  container, on its loopback [M], and the watcher forwards it to this machine's `localhost`
  [M, a compose-published port, 2026-12-16].
- **Inner containers reach the network through the transparent catch-all.** They carry no
  proxy variables: with them, a request to a sibling by name would go to the gate. An env with
  `transparent = false` has inner containers with no way out, which `umpio docker on` says.

### The tun link

A dev container has no network card on any runtime. Its one link is a tun device to its gate:
on podman and Docker `sandbox net` connects to the gate's socket in the env's `link` volume,
which the dev mounts read-only; on Apple the dev listens on a published socket and the watcher
joins it to the gate's. Inner containers are NAT'd out of `tun0` by the same netfilter path as
out of an `eth0`.

- **gVisor** makes the tun but refuses the ioctls that configure an interface
  (`SIOCSIFADDR`, `SIOCSIFFLAGS`: "Not a tty"), so both ends set theirs up over netlink, which
  Apple's kernel takes too [M]. A gVisor dev runs on the `-link` wrapper (`--network=none`):
  runsc copies no interface that is down from the container's namespace, and podman's
  `--network none` leaves its loopback down, so without the flag the sandbox has no loopback
  and a published port on `127.0.0.1` answers nothing [M, 2026-12-29]. `--host-uds=open` lets
  it connect to the gate's socket, the one socket of the VM's in its mounts [M].
- **SELinux** in umpio's VM: `container_t` may not open `/dev/net/tun` (`tun_tap_device_t`), and
  a Docker env under crun (`container_engine_t`) may not `connectto` the gate's `container_t`
  socket [M]. umpio's VM gets a policy module of umpio's with exactly those two rules
  (`machine::TUN_POLICY`). A Linux host can't take a module without root, and the boolean that
  would do (`container_use_devices`) opens every device to every container, so there the gate,
  the vault and crun devs run as `container_engine_t`, which reaches the tun and each other's
  sockets: it may `connectto` only a socket of its own type, and the gate connects to the
  vault's. On Fedora CoreOS 45, enforcing, crun, gVisor and Docker envs (crun and gVisor) all
  start, reach the vault and leave no AVC denial [M, 2026-12-30].
- **Throughput** over the link, with iperf3 (dev to gate / gate to dev) [M, 2026-12-17]:

  | Dev container | MTU 1400           | MTU 65000            | a bridge, for scale  |
  | ------------- | ------------------ | -------------------- | -------------------- |
  | gVisor        | 566 / 498 Mbit/s   | 10.5 / 11.9 Gbit/s   | 38.6 / 37.0 Gbit/s   |
  | crun          | 6.90 / 6.86 Gbit/s | 19.3 / 19.7 Gbit/s   | 46.6 / 46.2 Gbit/s   |

  The link is a local socket, not a wire, so its MTU is 65000.

### What an inner container can mount

Everything the dev container sees, since the daemon is in it: `/workspace`, home, `/shares`, a
served mount (the FUSE mount is already in the dev container's mount namespace), `/run/umpio`
and the socket itself (Testcontainers' Ryuk binds it [M, petclinic]). That is what root in the
env reads through sudo. Nothing outside the env becomes reachable: the gate's and vault's `ctl`
sockets are in their own containers, reached only through the runtime's `exec` [V].

### Lifecycle

- **Idle stop:** dockerd, containerd and their shims count as daemons that mean nothing on their
  own, like the ssh-agent; a container's processes count as any process does [V, `idle.rs`].
- **Export and import:** the archive leaves the `docker` volume out [V, the guide]; images
  come back from their registries and named volumes don't move. A flag to carry named volumes can follow
  demand.
- **Disk:** `disk.rs` counts the `docker` volume as the env's. `umpio prune` never removes a
  volume [V], so the way to give space back is `docker system prune` inside. Layers aren't
  shared between envs: a shared store would be a channel between them and would serve one
  env's private image to another that knows its digest.

## Decisions

### 1. Where the daemon runs

In the dev container. The alternatives:

- **A daemon sidecar per env, its socket shared over a volume.** The dev container would keep
  its dropped capabilities and `sudo = false` would keep meaning the user isn't root there. It
  loses what makes Docker feel like Docker: published ports land on the sidecar's loopback, not
  the env's (`localhost:5432` is the most common line in a compose-based project); a bind mount
  resolves in the sidecar, so only volumes mounted at the same paths in both work, and a served
  mount would have to pass into two containers. On Apple the sidecar is a second VM: the Docker
  API and every port would ride vsock links the watcher joins, which stall whole when one side
  stops reading [V, CLAUDE.md]. One architecture on one runtime in three is the lottery the
  parity rule forbids.
- **Rootless dockerd or podman inside, no added capabilities.** Needs `newuidmap` (setuid, so
  nothing under `no-new-privileges`, which is `sudo = false`), a user-space network and
  fuse-overlayfs. gVisor can't mount fuse-overlayfs and rootless podman doesn't run there
  [W, gvisor#13944, #15569]. Three kernels times rootless quirks, to protect a line (root in the
  env) that isn't the boundary.
- **A VM per env everywhere.** Apple's `container` is that already. Elsewhere it means nested
  virtualization inside umpio's VM (Apple silicon M3 or later, not WSL2 everywhere), or dropping
  podman and gVisor: a bigger matrix cut than the feature needs.
- **Running the devcontainer's own service as an inner container** (the env as a thin host).
  The agent, mise, umpio's root steps, SSH and the terminal would have to live one level
  further in, where umpio controls nothing. The measured way is the other one: the env plays
  the service, its siblings run inside [M, saleor].
- **The host's socket.** Never.

**`sudo = false`.** Access to the socket is root in the dev container
(`docker run --privileged -v /:/host`). With the boundary at the env's isolation that is
acceptable; it is what sudo gives. But `sudo = false` promises more: no root for the user, and
root's programs unchanged, which the self-test's `no_root` checks [V]. Keeping both settings on
would make that check a lie, so they exclude each other. A team's `umpio.toml` may say
`sudo = false` and ask for Docker; the review shows the two lines together and the developer
picks. `sudo = false` is refused on Apple [V, configuration.md], so it isn't a parity feature
either.

### 2. The runtime matrix

| Combination                                                                        | Verdict                                                                                     |
| ---------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| podman, gVisor (umpio's VM; Linux with `runsc`)                                    | runs Docker, the default                                                                    |
| podman, `isolation = "container"` (and Linux without `runsc`)                      | runs Docker (experiment 1)                                                                  |
| Apple's `container`                                                                | runs Docker                                                                                 |
| Docker under Sysbox (Sysbox CE, or Docker Desktop's Enhanced Container Isolation) | runs Docker; Sysbox must be Docker's default runtime [V]                                    |
| rootless Docker on Linux                                                           | counts as Docker without Sysbox unless experiment 2 shows otherwise                         |
| Docker Desktop without ECI, OrbStack, Colima, rootful Docker on Linux              | refused for Docker inside now; stops running envs in 0.10                                   |
| Docker with `[resources] oci_runtime`                                              | goes with them; the key goes                                                                |

- **Why drop and not refuse the feature there.** Refusing is the empty ticket. Offering it as a
  weaker choice isn't one either: a privileged container in Docker's VM is no sandbox, since it
  enters the VM's network namespace past the gate and reads the vault's memory. The
  developer's-choice rule covers what flows between sandboxes, not the removal of the boundary.
- **What it costs.** People whose only runtime is Docker Desktop or OrbStack install podman (or
  use Apple's `container` on macOS 26). Sysbox CE has amd64 and arm64 packages and a release
  from November 2026 [W]; ECI is a Business feature [W], unverified here. In practice Docker
  becomes a Linux-with-Sysbox runtime.
- **What it buys.** SECURITY.md's third claim loses "Docker's VM shares your folders, so an
  escape from a plain container there reaches them"; the Isolation section loses "With Docker
  and no gVisor, one kernel exploit lands as root in Docker's VM"; ROADMAP loses "user
  namespaces on Docker"; `mounts.rs` loses the privileged `nsenter` helper [V] unless rootless
  Docker stays.
- **`isolation = "container"` stays** (experiment 1, 2026-12-16). On umpio's VM (Fedora
  CoreOS, kernel 7.2.11, crun, cgroup v2, SELinux enforcing, rootless podman) the basic tests
  passed 4/4, the deny tests 4/4, and petclinic 84/84 in 71 s; images stayed on the volume
  through a stop and start; a `--privileged` inner container stayed in the env's ID range, with
  no disk device nodes and the env's SELinux type [M]. What it needs:
  - every capability, which here means every capability in the env's user namespace;
  - overlay2 on the `docker` volume, with `userxattr` (Docker warns that builds use no native
    diff);
  - `unmask=/sys/fs/cgroup:/proc/sys`: the cgroup has to be writable for runc, and `/proc/sys`
    for the sysctls dockerd sets in inner network namespaces. The kernel takes only namespaced
    sysctls from a user namespace;
  - `label=type:container_engine_t`: `container_t` can't write the cgroup; `container_init_t`
    can, but silently refuses runc's proc mount; `label=disable` works too, but as `spc_t`,
    unconfined;
  - the env's processes in a child cgroup before dockerd starts, so the root can hand
    controllers down (Docker's dind entrypoint does the same);
  - nothing for seccomp: the default profile stays.

  The price is in kind what the setting already costs, but larger: every capability in a user
  namespace opens the kernel code that a user namespace gates, such as nf_tables and mounts of
  overlay, tmpfs, proc and sysfs, to the env, on the kernel that holds every env and the vault
  [I]. `container_engine_t` is also looser than `container_t` [I].

### 3. gVisor

- **Flags per kind of dev container, on wrappers side by side.** Podman keeps a container's
  runtime path but not its flags, so each set of flags is a wrapper (`machine::Wrapper`): the
  plain one runs dev containers an older umpio made with a network card, `-link` every dev
  container on its tun link, and `-docker` a Docker env's, which adds `--net-raw` (raw sockets)
  and `--allow-packet-socket-write`, which lets the sandbox "craft arbitrary network packets"
  [W, gVisor's tutorial] and which Docker 28 and later need for the ARP they send. `--cap-add`
  grants nothing on the VM's kernel: the sentry holds no host capabilities [W]. What the flags
  add is reach from the sandbox to its own link, which ends at the gate
  ([Security](#security)).
- **The image store is overlay on the volume.** Overlayfs in gVisor needs a tmpfs upper layer,
  and a tmpfs at `/var/lib/docker` is gVisor's own recommendation [W], but it holds the images
  in the VM's RAM (petclinic's three took 1.3 GB [M]) and drops them at every stop. Older
  releases corrupted a store on a gofer-backed volume (gvisor#15569) or panicked on a rename
  between hard links (#15751), which ended the env. gVisor #18637 (merged 2026-12-18) leaves
  two copied-up hard links to one upper file as they are on rename [W], and `release-20261229.0`
  passes unchanged (experiment 6, 2026-12-29): both triggers rename as Linux does and the env
  keeps running; the basic tests, a libc6 and libcap2 reinstall in an inner container and a
  70-layer image pass on a new store; after a stop and `up` all six images are kept and run,
  and compose comes up with no pull [M, `scripts/exp6-rel.sh`, `results/exp6-rel-podman.out`].
  Pulling and unpacking 1.7 GB took the sentry 120 to 250 MB [M]. umpio's gVisor is that
  release, and `docker_refused` names `umpio setup` on an older one. The fallbacks (a
  file-backed tmpfs, containerd's content store on the volume) would still drop images, or the
  work of unpacking them, at every stop, so they weren't built.
- **Networking.** No nftables (test-only in gVisor [W]) and no `addrtype` match, so
  `iptables-legacy` and Docker's `iptables` off, with umpio's own MASQUERADE [M]. Docker's
  embedded DNS programs its DNAT through the `iptables` binary, so the legacy build has to be
  the one named `iptables` or compose service names don't resolve [M]. `sandbox dockerd` owns
  all of it.

### 4. The setting

```toml
docker = true                 # a Docker daemon inside the env (`umpio docker on`)
```

| Where           | May it set `docker`                       |
| --------------- | ----------------------------------------- |
| the env's file  | yes                                       |
| `config.toml`   | yes, for every env (the user's own file)  |
| `umpio.toml`    | no; `[needs] docker = true` asks          |
| baseline        | `docker = false` takes it away            |

`Need::Docker` in `needs.rs` carries its check (`env::own` has it), its review line and its
question, and writes the answer to the developer's env file [V]. A sandbox request can't ask
for it: it changes the dev container, not a rule. After the step that writes it, one summary:
Docker inside, on; the `docker-hub` preset it added; `umpio docker off -e <env>`.

### 5. Egress and credentials

- **A preset per registry**, read-only (`/v2/**` and the token endpoint), with `[[redirect]]`
  for blobs, so a storage host opens only for the exact URL the registry named, for ten
  minutes, without the client's authorization [V, `redirects.rs`]:

  | Preset       | Hosts                                    | Redirects to                                                                                                                                                       |
  | ------------ | ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
  | `docker-hub` | `registry-1.docker.io`, `auth.docker.io` | `production.cloudfront.docker.com`, `production.cloudflare.docker.com` [M]; an R2 bucket host and `docker-images-prod.s3.dualstack.us-east-1.amazonaws.com` [W] |
  | `ghcr`       | `ghcr.io`                                | `pkg-containers.githubusercontent.com` [M]                                                                                                                         |

  Docker Hub picks its backend per request [W], which is the case redirects were made for: an
  open `[[rule]]` on an S3 or R2 host would trust every bucket there. The preset test checks
  the targets [V]. `umpio docker on` adds `docker-hub`. A registry preset is like `npm`: it lets
  the env run anyone's code, inside.
- **Pushes** are a write rule on a registry host, the developer's to add; no preset writes.

#### The CA in inner containers

Inner containers lack the env's CA, so HTTPS through the gate fails to verify [M]. The `runc`
wrapper adds to each container's spec a read-only bind of the env's bundle (public roots plus
the env's CA) at `/dev/umpio-ca-bundle.pem`, in the container's `/dev` tmpfs, and the variables
of `shared::CA_VARS` that name it where the image sets none, then runs runc. A spec it can't
read is passed on untouched.

- **Outside a build**, each system bundle the image holds (`/etc/ssl/certs/ca-certificates.crt`,
  and the Red Hat and Alpine ones, links followed in the image's root, as Fedora's and UBI's
  are links [M, 2026-12-30]) gets a
  bind of its own roots followed by the env's bundle, for clients that read only that, and so
  does a file the image's own CA variable names: curl's image sets
  `CURL_CA_BUNDLE=/cacert.pem`, which kept it from verifying the gate [M]. The image's roots
  stay for a CA of its own, such as a company's in a base image. The merged files are written
  into the container's bundle folder, which goes with the container; an image bundle over
  4 MiB is left as it is.
- **A build step** (one of BuildKit's bundles) keeps its system bundle: a bind there makes
  `apt-get install ca-certificates` fail, on a rename onto a mount point [M, experiment 6].
  The bundle goes in `/dev` because runc makes a file to bind onto where none is, which a build
  step's layer would keep anywhere else [V]. An Alpine build step fetches over HTTPS and its
  image holds nothing of umpio's [M]. A build step whose client reads only the system
  bundle (apt over HTTPS) needs the Dockerfile's own CA step, as behind any corporate proxy, and
  the guide says so.
- **Why not the alternatives:** a `daemon.json` can name a runtime but can't add mounts or
  variables by itself; Docker has no OCI hook setting; `~/.docker/config.json` proxies add
  variables to containers the CLI makes, not Testcontainers'; a CA baked into images at build
  changes what the developer ships.
- **Java** reads its own trust store; what init.sh does for the env's JDKs doesn't reach an
  inner container. Named in the guide, not solved.

### 6. Image architecture

An amd64-only image on an arm64 Mac fails with `exec format error` [M, the Postgis subtest].

| Runtime             | Could it emulate                                                                                                         |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| gVisor              | no: no `binfmt_misc` [M]                                                                                                 |
| Apple's `container` | `--rosetta` exists on `container run` [W]; whether the dev VM's registration reaches inner containers is unmeasured |
| Sysbox              | whatever its host registered                                                                                             |

One of three can't, so none does: umpio enables no Rosetta share and registers no qemu. The
`runc` wrapper reads the ELF header of the container's entry program (found in its root on its
`PATH`, links followed as the container would) and, for another architecture, refuses with one
line naming the image's platform and the env's, written to runc's `--log`, which Docker shows
as the error. Emulation becomes a feature when gVisor can do it.

## Breaking changes and their migration

| Change                                    | Who notices                                                         | Migration           |
| ----------------------------------------- | ------------------------------------------------------------------- | ------------------- |
| Plain Docker is no runtime                | installs with `runtime = "docker"` on a daemon without Sysbox       | below               |
| `[resources] oci_runtime` goes            | env files that set it                                               | a `MIGRATIONS` step |
| A Docker env's root holds every capability | SECURITY.md's Isolation section                                    | docs                |

- **Plain Docker, in two releases.** In the release that ships `docker = true`, `umpio setup`
  offers a Docker daemon without Sysbox only to a machine already on it, Docker inside is
  refused there, and an env still starts, with one line naming `umpio setup --runtime podman`
  and [moving envs](../guides/moving-envs.md) (`env::PLAIN_DOCKER`). In 0.10, which already
  breaks by taking luoto's bridge out [V], `up` refuses there; `down`, `export`, `pull`, `rm`
  and `uninstall` keep working so every env can leave. `umpio export` and `umpio import` are
  the move [V, `transfer.rs`].
- **Format 3 to 4** (`format.rs`, one step, its note naming each key it drops): removes
  `[resources] oci_runtime` ("`oci_runtime` is gone: Docker runs envs under Sysbox only"). A
  test loads a format-3 file with it, and `cli/tests/fixtures/upgrade/` gains an env file that
  sets it.
- **`docker` and `[needs] docker`** are new keys: no step. A `umpio.toml` with `[needs] docker`
  changes nothing an older one may hold, so it upgrades without a word.

## Security

Against SECURITY.md, section by section.

- **Trust boundaries.** The untrusted column gains the env's Docker daemon, its config, its
  images and containers. umpio reads nothing from dockerd that it then trusts.
- **Network.** Inner containers are NAT'd behind the dev container's address and meet the same
  gate [M]. A Docker env can send what other envs can't: raw and packet sockets (gVisor),
  `NET_ADMIN` and `NET_RAW` in its namespace (crun, Sysbox), IP forwarding in the dev VM
  (Apple); so spoofed sources, other IP protocols, IPv6 router advertisements. None of it
  reaches anything but the gate, by construction: the dev container has no network card; the
  gate's end of the link writes into its tun only IPv4 from the dev's address
  (`shared::tun`'s `only_from`); a tun carries packets, not frames, so there is no ARP; and the
  gate refuses its end of the link while its namespace forwards IPv4 or IPv6 [V,
  `gate/src/system.rs`].

  Experiment 3 (2026-12-16) is why every runtime is on the link. With the dev on podman's
  internal bridge, crafted packets from a dev container holding every capability reached
  nothing outside the env: ICMP, UDP, GRE, SCTP and a spoofed SYN through the gate; routes
  around it to the internet, the Mac and its `localhost`; another env's gate, dev container
  and the vault; an ARP reply claiming the gate's address [M]. An IPv6 router advertisement
  didn't hold: the gate's internal interface and podman's rootless namespace, which holds every
  env's bridge and the vault's network, both took it and a default route via the dev container
  [M]. On Apple, already on the link, the gate's end dropped it [M]. The link removes the dev's
  layer 2 reach on every runtime, with one path for all.

  The self-test has no probes of its own for this. A tun has no ARP to claim, and a spoofed
  packet the gate wrongly took would be answered out of the gate's egress network, never back
  over the link, so a probe in the env can't see it fail. The gate's filter has its unit test
  (`the_gates_end_takes_only_ipv4_from_the_devs_address` in `shared/src/tun.rs`).
- **Isolation.** "Root in the dev container holds podman's default capabilities only" is true
  of envs without Docker. A Docker env holds every capability, inside gVisor's sentry (none on
  the VM's kernel [W]), inside Apple's VM, or inside the env's user namespace. On Apple, root
  can now reach the VM's devices and its init agent; the VM is the env's own and the boundary
  was always Apple's virtualization. Under crun and Sysbox the kernel surface a namespaced root
  reaches is larger than a capability-less root's, which is the known price of both.
- **sudo.** Excluded with Docker, as above; `no_root` stays honest.
- **Secrets.** The vault, the gate's ctl socket and other envs are no nearer. `/run/umpio` and
  the env's ssh-agent socket can be bound into an inner container: the same code already reads
  them.
- **Filesystem, shares, mounted folders.** An inner container binds only what the dev
  container sees. A mounted folder was already the folder itself.
- **Storage redirects.** Registry blobs use the existing permit: exact URL, read, ten minutes,
  no client auth. No preset opens a storage host by rule.
- **Installs and project settings.** A `umpio.toml` can't turn Docker on. An image is anyone's
  code with root in the env.
- **Availability.** Images fill the disk the envs and the vault share [V, Limits]; a per-env
  cap on the volume is open.
- **Self-test.** Runs before dockerd starts (the socket is held, the daemon isn't up), so the
  test's meaning doesn't depend on the daemon's rules.
- **Baseline.** `docker = false` joins what it takes away, with `rules::risks`' refusal naming
  it; `compile` leaves the setting out of an env that has it and `up` says the command that
  removes it.

## Still open

- **Projects.** Detection at `init` (`detect.rs`, and `deps::detect_in_env` for a clone): a
  compose file, a devcontainer feature `docker-in-docker` or `docker-outside-of-docker`, a
  `dockerComposeFile`, a Testcontainers dependency, offered as a question whose first answer is
  no, inside `init::offer`, with the gaps a compose file shows as lines (binds outside
  `/workspace`, `platform: linux/amd64` on Apple silicon, `host.docker.internal`).
  `devcontainer.json` read as detection reads version files: untrusted, size-capped, shown
  through `text::display`, turned into suggestions the user confirms (`forwardPorts` to `ports`,
  `postCreateCommand` to `[install] run`, other features listed as not applied). And
  `[services]`, ROADMAP's "Services that come back … then sidecars" in one table: compose files
  brought up inside on every start, the service the env itself plays, the siblings' names
  written to `/etc/hosts` and `NO_PROXY` (without that, HTTP to a sibling by name went to the
  gate and got its 403 [M, saleor]), a `[services]` container counting for no idle look, and
  `[services]` images named in a `umpio.toml`'s review.
- **Private registries.** `[[credentials.registry]]` (host, a username and token ref, `repos`,
  `push = false`): the vault trades the secret for the registry's short-lived bearer token at a
  token endpoint pinned per registry in a data file, never at whatever realm a 401 names, and
  the gate adds it on `/v2/<repo>/**` for the listed repositories, as with Azure's
  [V, the pattern in `azure_identity.rs`]. ghcr reuses `[[credentials.github]]`'s token. Then
  `quay`, `mcr` and `gcr` presets.
- **Plain Docker removed** in 0.10, with format 4.
- **The `go` preset and testcontainers-go.** The preset denies modules on `go.yaml.in`,
  `dario.cat`, `cyphar.com`, `gonum.org`, `go.opencensus.io`, `gotest.tools` and `tags.cncf.io`
  [M], which testcontainers-go needs. Those are vanity hosts whose owners see lookups, the
  reason the preset leaves such hosts out [V], so the answer is a clearer denial naming the
  allow lines, not a wider preset.

## Still to measure

Numbered as on the prototype's branch; experiments 1, 3 and 6 are settled above, and 4 and 5
were fallbacks experiment 6 made unneeded.

- **Experiment 2, rootless Docker on Linux** (Ubuntu 26.04): Docker inside with the dev
  container `--privileged` inside RootlessKit's namespace, and a check that nothing of the
  user's is reachable beyond what a plain container there reaches. Decides whether rootless
  Docker stays a runtime.
- **Experiment 7, the CA in builds:** a Dockerfile from `scratch` and one on UBI, under the
  wrapper.
- **Experiment 8, named volumes on the gofer-backed volume** (gVisor): Postgres and MySQL data
  directories through a stop and start (`fsync`, `O_DIRECT`, file locks); a unix socket bound in
  a volume (#15569 notes `sun_path` length).
- **Experiment 9, idle cost:** dockerd's and containerd's resident memory idle, per runtime;
  the time from the socket's first connection to an answer; a Docker env's tools volume with
  `umpio-docker` in it; twenty Docker envs started at once.
- **Experiment 10, ports:** a compose stack with 30 published ports against the forwarding cap
  of 256; inner containers' traffic at docker0's MTU over a link of 65000 [I].
- **Experiment 11, Sysbox restarted under running envs** (the unattended-upgrade case [M]):
  what `doctor` can see of it, and whether `up` can tell a wiped `/var/lib/sysbox` from a
  healthy one and restart the env and the vault with one line.
- **Experiment 12, Docker Desktop's ECI,** if a Business licence turns up: the end-to-end case.
- **Experiment 13, Rosetta on Apple's `container`,** for the record only: `--rosetta` on the
  dev VM, then an amd64 image in an inner container.
- **Experiment 14, registry redirects:** a pull of a large image from each preset's registry
  with only the preset on, counting the redirect targets seen over a day, and a layer that
  takes longer than the permit's ten minutes.
