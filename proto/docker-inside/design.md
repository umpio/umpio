# Docker inside an env

A design note, drafted 2026-12-15 from the prototype on `proto/docker-inside`
(`UMPIO_PROTO_DOCKER`, `cli/src/env.rs`) and its scripts. Nothing here is in the tree yet.

Each claim carries where it comes from: **[M]** measured by the prototype, **[V]** read in this
repo's code or docs, **[W]** read in someone else's docs or issue tracker, **[I]** inferred and
not yet checked. Everything marked [I] has an experiment under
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
  env's isolation (gVisor's sentry, Apple's VM, Sysbox's user namespace) and the gate, which
  denied inner containers by name, by address, over plain HTTP and from a
  `--privileged --network host` inner container on all three [M].
- **It is a setting, off by default, offered when the project shows it wants it.**
  `umpio docker on -e <env>`, `umpio init --docker`, a question at `init` when a compose file, a
  devcontainer's Docker feature or a Testcontainers dependency is found. A `umpio.toml` can
  only ask (`[needs] docker = true`). The organization baseline can take it away.
- **A Docker env's dev container holds every capability, inside its isolation only.** On gVisor
  it runs on a second wrapper with raw and packet sockets; other envs keep today's wrapper and
  today's dropped capabilities.
- **`docker = true` and `sudo = false` don't go together.** The socket is root in the env.
  `umpio docker on` and `up` say so in one line with `umpio sudo on -e <env>`.
- **Each env has a `docker` volume.** Named volumes always persist across a stop and
  `up --recreate`. Images persist on every runtime. On gVisor, Docker's store is an overlay
  on that volume, which needs gVisor `release-20261229.0` or later (experiment 6).
- **Docker without a user namespace per container stops being a runtime.** Docker Desktop
  (without Enhanced Container Isolation), OrbStack, Colima and rootful Docker on Linux can run
  a nested daemon only with `--privileged`, which is root in Docker's VM: past the gate, into
  the vault, into the folders that VM shares. The parity rule leaves two choices, no Docker
  inside anywhere or no plain Docker, and the second also removes the one runtime where the
  filesystem claim carries an asterisk today (SECURITY.md, "Docker's VM shares your folders")
  [V].
- **Registries are presets with redirects**, one per registry, read-only. Private registries
  get a credential kind whose token the vault mints and the gate adds; until then
  `docker login` inside is the developer's choice, a secret inside.
- **No emulation.** An image built only for another architecture fails with a line that says
  so, on every runtime.

## How it is put together

| | podman, gVisor | podman, `isolation = "container"` | Apple's `container` | Docker under Sysbox |
| --- | --- | --- | --- | --- |
| Status | measured [M] | not measured [I] | measured [M] | measured [M] |
| Runtime | `umpio-runsc-docker`: `RUNSC_FLAGS` plus `--net-raw --allow-packet-socket-write` | crun, the env's ID range | its VM, `sysctl.net.ipv4.ip_forward=1` as a kernel argument | `sysbox-runc` |
| Capabilities | all, in the sentry | all, in the env's user namespace | all, in the VM | all, in its user namespace |
| dockerd | `--iptables=false --ip6tables=false`, `iptables-legacy`, a MASQUERADE rule for its pools | defaults (expected) | defaults, after `mount -o remount,rw /proc/sys` | defaults |
| Image store | sandbox-internal tmpfs | overlay2 on the volume (expected) | overlay2 on the volume | overlay2 on the volume |
| Kernel seen | 4.19.0-gvisor, cgroup v1 | the VM's, cgroup v2 | 6.18, cgroup v2 | the host's |

- **Docker comes from the tools volume, one pinned version.** A static Docker (engine, CLI,
  containerd, runc, compose, buildx) in the tools image, so every `image` gets the same daemon
  and the version is the one the e2e suite ran on three kernels. gVisor's needs change with
  Docker's version: v28 added the packet-socket requirement and v29's containerd image store
  changed where overlayfs sits [W]. The prototype used Debian's 26.1.5 and Docker's static 29
  [M]. Cost to measure: the tools volume is per env.
- **`sandbox dockerd` starts it.** The helper holds `/var/run/docker.sock` from init and starts
  dockerd (handing it the socket, `-H fd://`) at the first connection, with the flags the
  kernel it finds needs (`docker-setup.sh`'s `case`, in Rust). An env that never uses Docker
  runs no daemon: a fleet of a few dozen envs pays only for those that do. The socket's group
  is the env user's.
- **`sandbox runc` is dockerd's default runtime** and gives every inner container the env's CA
  ([CA](#the-ca-in-inner-containers)).
- **The dev container's spec changes only for a Docker env:** capabilities, the wrapper, the
  `docker` volume, Apple's kernel argument, and a label so a change of the setting makes the
  container anew (`up --recreate`, as `sudo` does [V]). podman keeps a container's runtime
  path, so the second wrapper costs nothing at run time [V].
- **dockerd's address pools are fixed by umpio** (`default-address-pools`) to a range outside
  `10.212.0.0/15`, the env and vault subnets [V], and written to `NO_PROXY` as a CIDR for the
  clients that read one.
- **`TESTCONTAINERS_HOST_OVERRIDE=localhost` is set in every Docker env.** Under Sysbox
  Testcontainers sees `/.dockerenv`, takes the bridge gateway for the Docker host, and its HTTP
  waits then go through `HTTP_PROXY` to the gate [M]. The daemon shares the env's network
  namespace on every runtime, so `localhost` is right everywhere and umpio sets it everywhere.
  It joins `shared::umpio_sets`.
- **Published ports forward as any port does.** With `--iptables=false` Docker's userland
  proxy listens in the dev container [M, the published-port test]; the watcher's port
  forwarding sees a listener [I, forwarding to this machine wasn't run].
- **Inner containers reach the network through the transparent catch-all.** They carry no
  proxy variables: with them, a request to a sibling by name would go to the gate. An env with
  `transparent = false` has inner containers with no way out, which `umpio docker on` says.

### What an inner container can mount

Everything the dev container sees, since the daemon is in it: `/workspace`, home, `/shares`, a
served mount (the FUSE mount is already in the dev container's mount namespace), `/run/umpio`
and the socket itself (Testcontainers' Ryuk binds it [M, petclinic]). That is what root in the
env reads today through sudo. Nothing outside the env becomes reachable: the gate's and vault's
`ctl` sockets are in their own containers, reached only through the runtime's `exec` [V].

### Lifecycle

- **Idle stop:** dockerd, containerd and their shims count as what init keeps, like the
  ssh-agent. A container's processes count as any process does [V, `idle.rs` counts all but
  init's], except a `[services]` container ([below](#devcontainerjson-and-services)), so a
  database umpio started keeps no env awake and one a test run started does while it runs.
- **Stop:** `autopull::stop` asks dockerd to stop its containers before the dev container
  goes, within the stop's deadline, so a database closes its files.
- **Export and import:** the archive leaves the `docker` volume out and says so in one line;
  images come back from their registries and named volumes don't move. A flag to carry named
  volumes can follow demand.
- **Disk:** `disk.rs` counts the `docker` volume as the env's; `umpio status` and `doctor`
  show it. `umpio prune` never removes a volume [V], so the way to give space back is
  `docker system prune` inside, which the line beside the size names. Layers aren't shared
  between envs: a shared store would be a channel between them and would serve one env's
  private image to another that knows its digest.

## Open questions, settled

### 1. Where the daemon runs

In the dev container. The alternatives:

- **A daemon sidecar per env, its socket shared over a volume.** The dev container would keep
  its dropped capabilities and `sudo = false` would keep meaning the user isn't root there.
  It loses what makes Docker feel like Docker: published ports land on the sidecar's
  loopback, not the env's (`localhost:5432` is the most common line in a compose-based
  project); a bind mount resolves in the sidecar, so only volumes mounted at the same paths in
  both work, and a served mount would have to pass into two containers. On gVisor two
  sandboxes share no network stack and a unix socket between them needs `--host-uds`. On
  Apple the sidecar is a second VM: the Docker API and every port would ride vsock links the
  watcher joins, which stall whole when one side stops reading [V, CLAUDE.md]. Sharing the
  network namespace would fix ports only under Sysbox. One architecture on one runtime in
  three is the lottery the parity rule forbids.
- **Rootless dockerd or podman inside, no added capabilities.** Needs `newuidmap` (setuid, so
  nothing under `no-new-privileges`, which is `sudo = false`), a user-space network and
  fuse-overlayfs. gVisor can't mount fuse-overlayfs and rootless podman doesn't run there
  [W, gvisor#13944, #15569]. Three kernels times rootless quirks, to protect a line (root in
  the env) that isn't the boundary.
- **A VM per env everywhere.** Apple's `container` is that already. Elsewhere it means nested
  virtualization inside umpio's VM (Apple silicon M3 or later, not WSL2 everywhere), or
  dropping podman and gVisor: a bigger matrix cut than the feature needs.
- **Running the devcontainer's own service as an inner container** (the env as a thin host).
  The agent, mise, umpio's root steps, SSH and the terminal would have to live one level
  further in, where umpio controls nothing. The measured way is the other one: the env plays
  the service, its siblings run inside [M, saleor].
- **The host's socket.** Never.

**`sudo = false`.** Access to the socket is root in the dev container
(`docker run --privileged -v /:/host`). With the boundary at the env's isolation that is
acceptable; it is what sudo gives today. But `sudo = false` promises more: no root for the
user, and root's programs unchanged, which the self-test's `no_root` checks [V]. Keeping both
settings on would make that check a lie, so they exclude each other: `umpio docker on` in an
env whose layers turn sudo off ends with the cause and `umpio sudo on -e <env>`; `up` with both
set does the same. A team's `umpio.toml` may say `sudo = false` and ask for Docker; the review
shows the two lines together and the developer picks. `sudo = false` is already refused on
Apple [V, configuration.md], so it isn't a parity feature today either.

### 2. The runtime matrix

| Combination | Verdict |
| --- | --- |
| podman, gVisor (umpio's VM; Linux with `runsc`) | stays, the default |
| Apple's `container` | stays |
| Docker under Sysbox (Sysbox CE, or Docker Desktop's Enhanced Container Isolation) | stays |
| podman, `isolation = "container"` (and Linux without `runsc`) | stays if experiment 1 passes; else the setting goes |
| rootless Docker on Linux | stays if experiment 2 passes; else it goes with plain Docker |
| Docker Desktop without ECI, OrbStack, Colima, rootful Docker on Linux | dropped |
| Docker with `[resources] oci_runtime` | dropped with them; the key goes |

- **Why drop and not refuse the feature there.** Refusing is the empty ticket. Offering it as
  a weaker choice isn't one either: a privileged container in Docker's VM is no sandbox, since
  it enters the VM's network namespace past the gate and reads the vault's memory. The
  developer's-choice rule covers what flows between sandboxes, not the removal of the boundary.
- **What it costs.** People whose only runtime is Docker Desktop or OrbStack install podman
  (or use Apple's `container` on macOS 26). Sysbox CE has amd64 and arm64 packages and a
  release from November 2026 [W]; ECI is a Business feature [W], and the served-mounts note
  already marks it unverified [V]. In practice Docker becomes a Linux-with-Sysbox runtime.
- **What it buys.** SECURITY.md's third claim loses "Docker's VM shares your folders, so an
  escape from a plain container there reaches them"; the Isolation section loses "With Docker
  and no gVisor, one kernel exploit lands as root in Docker's VM"; ROADMAP loses "user
  namespaces on Docker"; `mounts.rs` loses the privileged `nsenter` helper [V] unless rootless
  Docker stays.
- **`isolation = "container"` is worth keeping if it works.** Its dev container already has an
  ID range of its own [V], so every capability there is one inside a user namespace, which is
  what Sysbox grants. It would be the Docker-heavy choice: overlay2 on a volume, images kept,
  cgroup v2, a real kernel for the databases people run in compose, at the price it has today
  (the VM's kernel is the boundary). All of this is [I] until experiment 1.

### 3. gVisor

- **Flags per Docker env, on a second wrapper.** `--net-raw` gives the sandbox raw sockets and
  `--allow-packet-socket-write` lets it "craft arbitrary network packets" [W, gVisor's
  tutorial], which Docker 28 and later need for the ARP they send. `--cap-add` grants nothing
  on the VM's kernel: the sentry holds no host capabilities [W]. What the flags add is reach
  from the sandbox to its network: frames and packets of any shape toward the gate and the
  env's bridge, which today's envs can't send ("it can't open raw sockets", SECURITY.md [V]).
  The env's network holds the dev container and its gate only [V]. Giving that to every env
  for the sake of a few buys nothing, so only Docker envs get it, and experiment 3 checks
  what a crafted packet reaches.
- **The image store.** Overlayfs in gVisor needs a tmpfs upper layer; a tmpfs at
  `/var/lib/docker` is gVisor's own recommendation [W], but it holds the images in the VM's
  RAM (petclinic's three took 1.3 GB [M]) and drops them at every stop. Overlay on the
  gofer-backed volume works from `release-20261229.0` [M, experiment 6]. Before it, older
  releases corrupted the store (gvisor#15569) or panicked on a rename between hard links
  (#15751). fuse-overlayfs can't be mounted [W], and vfs copies every layer whole. So Docker's
  whole store is the `docker` volume at `/var/lib/docker`, as on the other runtimes, and
  umpio's pinned gVisor is that release or later.
- **Persistence, as a contract:** named volumes, images and build cache survive a stop and
  `up --recreate` and go with `umpio rm`, on every runtime.
- **Networking.** No nftables (still test-only in gVisor [W]) and no `addrtype` match, so
  `iptables-legacy` and `--iptables=false` with umpio's own MASQUERADE [M]. Docker's embedded
  DNS programs its DNAT through the `iptables` binary, so the legacy alternative must be the
  default one or compose service names don't resolve [M]. `sandbox dockerd` owns all of it.

### 4. The setting

```toml
docker = true                 # a Docker daemon inside the env (`umpio docker on`)
```

| Where | May it set `docker` |
| --- | --- |
| the env's file | yes |
| `config.toml` | yes, for every env (the user's own file) |
| `umpio.toml` | no; `[needs] docker = true` asks |
| baseline | `docker = false` takes it away |

- **`Need::Docker`** in `needs.rs`: its check (`env::own` has it), its review line ("Docker
  inside the env: root inside for the env's user" and, on gVisor, "raw sockets"), its
  question, and the answer written to the developer's env file [V, the shape of `needs.rs`].
  A sandbox request can't ask for it: it changes the dev container, not a rule.
- **Detection at `init`** (`detect.rs`, and `deps::detect_in_env` for a clone): a compose
  file, a devcontainer feature `docker-in-docker` or `docker-outside-of-docker`, a
  `dockerComposeFile`, a Testcontainers dependency in a manifest. It is offered as a
  question whose first, preselected answer is no: a weaker choice is written only when picked
  [V, CLI conventions]. The question is part of `init::offer`, beside the presets and
  toolchains, so the answer goes into the env file in the same command, and nobody types
  `init` again. For a folder, it comes before the env exists. For a clone, the files are read
  in the running env, so after a yes `init` recreates the dev container itself, keeping the
  volumes. Without a terminal, the offer prints the scripted form (`--docker`), as `offer`
  prints `--yes` today [V, `init.rs` `offer`].
- **What init says about a compose file:** the gaps it can see, as lines under the offer and
  not as questions: binds outside `/workspace` (they resolve inside the env, so `~/.aws` is
  empty there), `platform: linux/amd64` or images without an arm64 build on Apple Silicon,
  and `host.docker.internal`, which needs `umpio allow --private`. A compose stack the
  developer runs as it is works on the same dockerd. A compose-published port reaches the
  Mac's `localhost` through auto-forward [M, 2026-12-16].
- **One summary** after the step that writes it: Docker inside, on; the presets it added
  (`docker-hub`, and those the project's image names showed); `umpio docker off -e <env>`.

#### devcontainer.json and services

Read at `init` as detection reads version files: untrusted text, size-capped, shown through
`text::display`, turned into suggestions the user confirms, never a live config.

| devcontainer.json | Becomes |
| --- | --- |
| `image`, `build.dockerfile` | named in the summary, not applied: the env's image must carry umpio's contract. A later step may build it inside and use it. |
| features `docker-in-docker`, `docker-outside-of-docker` | `docker = true`; the second finds the inner daemon's socket where it expects the host's [M, testcontainers-go] |
| other features | listed as not applied |
| `dockerComposeFile` + `service` | `[services]`: the env plays `service`, the rest run inside |
| `forwardPorts` | `ports` |
| `postCreateCommand` | `[install] run`, shown in full before the yes |

```toml
[services]                    # brought up inside on every start: `docker compose up -d`
compose = [".devcontainer/docker-compose.yml"]
as = "saleor"                 # the service this env is; its siblings run as containers
```

`[services]` is ROADMAP's "Services that come back … then sidecars" in one table. umpio reads
the service names from the files, writes them to `/etc/hosts` with their containers'
addresses once up, and adds them to `NO_PROXY` for every shell: without that, HTTP to a
sibling by name went to the gate and got its 403 [M, saleor]. A compose stack the developer
starts by hand gets no names; its published ports on `localhost` work as anywhere.

### 5. Egress and credentials

- **A preset per registry**, read-only (`GET`, `HEAD` on `/v2/**` and the token endpoint),
  with `[[redirect]]` for blobs, so a storage host opens only for the exact URL the registry
  named, for ten minutes, without the client's authorization [V, `redirects.rs`]:

  | Preset | Hosts | Redirects to |
  | --- | --- | --- |
  | `docker-hub` | `registry-1.docker.io`, `auth.docker.io` | `production.cloudfront.docker.com`, `production.cloudflare.docker.com` [M]; an R2 bucket host and `docker-images-prod.s3.dualstack.us-east-1.amazonaws.com` [W, third-party reports] |
  | `ghcr` | `ghcr.io` | `pkg-containers.githubusercontent.com` [M] |
  | `quay`, `mcr`, `gcr` | theirs | to measure |

  Docker Hub picks its backend per request [W], which is the case redirects were made for: an
  open `[[rule]]` on an S3 or R2 host would trust every bucket there. The preset test checks
  the targets [V]. `umpio docker on` adds `docker-hub`; the rest come from the image names
  detection finds. A registry preset is like `npm`: it lets the env run anyone's code, inside.
- **Private registries: `[[credentials.registry]]`** (host, a username and token ref,
  `repos`, `push = false`). The vault trades the secret for the registry's short-lived bearer
  token, at a token endpoint pinned per registry in a data file (`shared/registries/`), never
  at whatever realm a 401 names; the gate adds it on `/v2/<repo>/**` for the listed
  repositories, `GET` and `HEAD` unless `push`. The client never sees a 401, so nothing logs
  in and no token is in the env, as with Azure's [V, the pattern in `azure_identity.rs`].
  ghcr reuses `[[credentials.github]]`'s token. Until this ships, `docker login` inside works
  under an allow rule and is a secret inside, in `~/.docker/config.json`; the guide says so.
- **Pushes** are a write rule on a registry host, the developer's to add; no preset writes.

#### The CA in inner containers

Inner containers lack the env's CA, so HTTPS through the gate fails to verify [M].

- **A runtime wrapper, in Rust: `sandbox runc`,** registered in dockerd's config as the
  default runtime (and, if BuildKit's executor ignores that, also first on `PATH` as `runc`,
  which is what the prototype's shell wrapper did [M]). As `runc-ca.sh` does, it adds to each
  container's spec a read-only bind of `/etc/umpio/ca-bundle.pem` (public roots plus the env's
  CA) and `shared::CA_VARS`, then runs runc. No `jq`, a strict parse, and a spec it can't read
  is passed on untouched.
- **Why not the alternatives:** a `daemon.json` can name a runtime but can't add mounts or
  variables by itself; Docker has no OCI hook setting; `~/.docker/config.json` proxies add
  variables to containers the CLI makes, not Testcontainers'; a CA baked into images at
  build changes what the developer ships.
- **The system bundle path** (`/etc/ssl/certs/ca-certificates.crt`, and the Red Hat and Alpine
  ones) is bound over only in containers that aren't build steps, and only where the image
  has the file. In a build, a bind there makes `apt-get install ca-certificates` fail (a
  rename onto a mount point) and leaves an empty file in the layer of an image that had none
  [I, experiment 7]. Builds get the bundle at umpio's path and the variables; a build step
  whose client reads only the system bundle (apt over HTTPS) needs the Dockerfile's own CA
  step, as behind any corporate proxy, and the guide says so.
- **Java** reads its own trust store; whatever init.sh does for the env's JDKs doesn't reach
  an inner container. Named in the guide, not solved.

### 6. Image architecture

An amd64-only image on an arm64 Mac fails with `exec format error` [M, the Postgis subtest].

| Runtime | Could it emulate |
| --- | --- |
| gVisor | no: no `binfmt_misc` [M] |
| Apple's `container` | `--rosetta` exists on `container run` [W]; whether the dev VM's registration reaches inner containers is unmeasured |
| Sysbox | whatever its host registered |

One of three can't, so none does: umpio enables no Rosetta share and registers no qemu, and
`sandbox runc` checks the ELF header of the container's entry program against the env's
architecture and fails with one line: the image's platform, the env's, and that umpio runs
images for the env's architecture only. Emulation becomes a feature when gVisor can do it.

## Breaking changes and their migration

| Change | Who notices | Migration |
| --- | --- | --- |
| Plain Docker is no runtime | installs with `runtime = "docker"` on a daemon without Sysbox (or, if experiment 2 fails, not rootless) | below |
| `[resources] oci_runtime` goes | env files that set it | a `MIGRATIONS` step |
| `isolation = "container"` goes (only if experiment 1 fails) | env files that set it, the baseline's `gvisor` | a `MIGRATIONS` step |
| A Docker env's root holds every capability | SECURITY.md's Isolation paragraph | docs |

- **Plain Docker, in two releases.** In the release that ships `docker = true`: `umpio setup`
  no longer offers a Docker daemon without Sysbox; an env there still starts, and `up` says
  once per command that this runtime goes in the next minor, with `umpio setup --runtime
  podman` and [moving envs](../guides/moving-envs.md); `umpio docker on` there ends with the
  same two commands. In the next minor: `up` refuses there; `down`, `export`, `pull`, `rm` and
  `uninstall` keep working so every env can leave. `umpio export` and `import` are the move
  [V, `transfer.rs`]. The removal belongs in a minor that is already breaking; 0.10 takes
  luoto's bridge out [V], so the warning can ship in 0.9.x and the refusal in 0.10 or 0.11.
- **Format 3 to 4** (`format.rs`, one step, its note naming each key it drops [V, the rule in
  CLAUDE.md]): removes `[resources] oci_runtime` ("`oci_runtime` is gone: Docker runs envs
  under Sysbox only"); if experiment 1 fails, also removes `isolation` ("every podman env runs
  on gVisor") and the baseline file's `gvisor` key. A test loads a format-3 file with each.
  `cli/tests/fixtures/upgrade/0.9.2/` gains an env file with both keys.
- **`docker`, `[services]`, `[[credentials.registry]]` and `[needs] docker`** are new keys:
  no step. A `umpio.toml` gains `[needs] docker` and `[services]`; neither changes what an
  older one may hold, so it upgrades without a word.
- **CHANGELOG:** Added (Docker inside an env; the presets), Changed (**Breaking:** Docker
  needs Sysbox), Removed (`oci_runtime`), Deprecated in the release before.

## Security

Against SECURITY.md, section by section.

- **Trust boundaries.** The untrusted column gains: the env's Docker daemon, its config,
  its images and containers. umpio reads nothing from dockerd that it then trusts; container
  names it prints go through `text::display`.
- **Network.** Unchanged in kind: inner containers are NAT'd behind the dev container's
  address and meet the same gate [M]. New in a Docker env: raw sockets and packet sockets
  (gVisor), `NET_ADMIN` and `NET_RAW` in the env's network namespace (Sysbox, `container`), IP
  forwarding in the dev VM (Apple). The env can now send what it couldn't: spoofed sources,
  other IP protocols, ARP. The claim to hold: none of it reaches anything but the gate. On
  Apple that holds by construction (no NIC; the tun link ends at the gate [V]), provided the
  gate's end drops what isn't from the dev address [I, experiment 3]. On podman and Sysbox it
  rests on the env's internal network forwarding nothing [I, experiment 3]. The self-test
  gains probes for a Docker env: a raw packet from another source address, a UDP datagram and
  a non-TCP protocol to a public address, an ARP claim on the gate's address, each failing.
- **Isolation.** "Root in the dev container holds podman's default capabilities only, on every
  runtime" becomes true of envs without Docker. For a Docker env: every capability, inside
  gVisor's sentry (none on the VM's kernel [W]), inside Apple's VM, or inside the env's user
  namespace. On Apple, root can now reach the VM's devices and its init agent; the VM is the
  env's own and the boundary was always Apple's virtualization. On `isolation = "container"`
  and Sysbox the kernel surface a namespaced root reaches is larger than a capability-less
  root's, which is the known price of both.
- **sudo.** Excluded with Docker, as above; `no_root` stays honest.
- **Secrets.** The vault, the gate's ctl socket and other envs are no nearer. `/run/umpio` and
  the env's ssh-agent socket can be bound into an inner container: the same code already
  reads them. Registry credentials follow the rule for every credential: in the vault, added
  by the gate on listed repositories, stripped from what the client sends on that host.
- **Filesystem, shares, mounted folders.** An inner container binds only what the dev
  container sees. A mounted folder was already the folder itself.
- **Storage redirects.** Registry blobs use the existing permit: exact URL, read, ten
  minutes, no client auth. No preset opens a storage host by rule.
- **Installs and project settings.** A `umpio.toml` can't turn Docker on; its `[services]`
  runs images the review names, as it names `image` and `[install] run` today, after the
  developer's yes. An image is anyone's code with root in the env.
- **Availability.** Images fill the disk the envs and the vault share [V, Limits]. On gVisor
  the store is capped RAM. `doctor` shows each env's Docker bytes; a per-env cap on the
  volume is open.
- **Self-test.** Runs before dockerd can start (the socket is held, the daemon isn't up),
  so the test's meaning doesn't depend on the daemon's rules.
- **Baseline.** `docker = false` joins what it takes away, with `rules::risks`' refusal
  naming it; `compile` leaves the setting out of an env that has it and `up` says the command
  that removes it.

## Phases

1. **The measurements that decide** (experiments 1 to 3): `isolation = "container"`, rootless
   Docker, crafted packets. They fix the matrix and the security section.
2. **`docker = true`:** the second wrapper and its record in `runsc-flags`; the spec change;
   the `docker` volume; Docker in the tools image; `sandbox dockerd` and `sandbox runc`;
   `umpio docker on|off`, `init --docker`; `docker-hub` and `ghcr` presets; the self-test's
   probes; the baseline key; `Need::Docker`; the briefing in `tools/AGENTS.md` and
   `sandbox status`; docs (a guide, Limits, SECURITY.md); the deprecation line on plain
   Docker. Tests: `gate-tests.sh` and `deny-tests.sh` become a `just e2e` case per runtime;
   `cli.rs` for the command and its refusals; `doc_tests.rs` for the guide; the preset test for
   the redirects.
3. **Projects:** detection; `devcontainer.json` at `init`; `[services]` with names in
   `/etc/hosts` and `NO_PROXY`; idle rules; stop order; disk and export. With it, the side
   finding: `umpio up --yes` accepts installs without a terminal, and `init --no-up --yes`
   carries its yes.
4. **Registries:** `[[credentials.registry]]`, vault minting, `quay`, `mcr`, `gcr` presets.
5. **gVisor's image store:** settled by experiment 6. The store on the volume and the bump of
   umpio's gVisor to `release-20261229.0` or later go in phase 2.
6. **Plain Docker removed,** format 4.

A separate fix the prototype found: the `go` preset denies modules on `go.yaml.in`,
`dario.cat`, `cyphar.com`, `gonum.org`, `go.opencensus.io`, `gotest.tools` and `tags.cncf.io`
[M], which testcontainers-go needs. Those are vanity hosts whose owners see lookups, the reason
the preset leaves such hosts out [V], so the answer is a clearer denial naming the two `umpio
allow` lines, not a wider preset.

## Still to measure

1. **`isolation = "container"` on podman** (umpio's VM, and Fedora rootless): the dev
   container with every capability in its ID range, `/proc/sys` writable for the network
   sysctls, dockerd with defaults and overlay2 on a volume. Pass: the four basic tests, the
   deny tests, petclinic. Record what it needed (`--security-opt unmask`, seccomp, cgroup
   delegation). Decides whether the setting stays.

   **Result, 2026-12-16: passes; the setting stays.** On umpio's VM (Fedora CoreOS, kernel
   7.2.11, crun, cgroup v2, SELinux enforcing, rootless podman), the basic tests passed 4/4,
   the deny tests 4/4, and petclinic 84/84 in 71 s. Images stay on the volume through a stop
   and start. A `:ro` bind from `/workspace` works. A `--privileged` inner container stays in
   the env's ID range, with no disk device nodes and the env's SELinux type. What it needed:
   - every capability, which here means every capability in the env's user namespace;
   - a `docker` volume at `/var/lib/docker`. overlay2 runs there with `userxattr`, and Docker
     warns that builds use no native diff;
   - `--security-opt unmask=/sys/fs/cgroup:/proc/sys`. The cgroup has to be writable for
     runc, and `/proc/sys` for the sysctls dockerd sets in inner network namespaces (IPv6 off
     on `eth0`, IP forwarding). The kernel accepts only namespaced sysctls from a user
     namespace;
   - `--security-opt label=type:container_engine_t`. `container_t` can't write the cgroup.
     `container_init_t` can, but it silently refuses runc's proc mount. `label=disable`
     works too, but as `spc_t`, unconfined;
   - the env's processes moved into a child cgroup before dockerd starts, so the root can
     hand controllers down (Docker's dind entrypoint does the same). crun has already
     chowned the cgroup to the env's root;
   - nothing for seccomp: the default profile stays;
   - for the CA wrapper's bind mounts, the source's locked flags (`nosuid`, `nodev`), which
     runc 1.1.15 otherwise drops when it remounts read-only.

   The price is in kind what the setting already costs, but larger: every capability in a
   user namespace opens the kernel code that a user namespace gates, such as nf_tables and
   mounts of overlay, tmpfs, proc and sysfs, to the env, on the kernel that holds every env
   and the vault [I]. `container_engine_t` is also looser than `container_t` [I].
2. **Rootless Docker on Linux** (Ubuntu 26.04, as the served-mounts note used): the same, with
   the dev container `--privileged` inside RootlessKit's namespace, and a check that nothing
   of the user's is reachable beyond what a plain container there reaches.
3. **Crafted packets from a Docker env,** per runtime, with a listener on the VM (or host)
   outside the env's network and a capture on the gate: a TCP SYN and a UDP datagram from a
   spoofed source to a public address; GRE and SCTP; IPv6 with a router advertisement; an ARP
   reply claiming the gate's address; a frame to the bridge's own address. Pass: nothing
   arrives outside the env's network, and the gate drops or denies the rest. On Apple, read
   `gate/src/system.rs`'s `tun_link` for a source check and send a packet from a `docker0`
   address with MASQUERADE removed.

   **Result, 2026-12-16: no packet got out anywhere, but podman fails on IPv6 router
   advertisements.** The run covered podman with a plain container, podman with gVisor (the
   second wrapper's raw and packet sockets) and Apple. Sysbox wasn't run, because its VM was
   gone. The probes ran from the dev container with every capability, which is a superset of
   what its inner containers can send. A listener on the Mac and one in another env's dev
   container caught nothing.

   | Probe | podman, plain container | podman, gVisor | Apple |
   |---|---|---|---|
   | ICMP, UDP, GRE, SCTP and a spoofed SYN through the gate | nothing out | nothing out | nothing out |
   | TCP and HTTP through the gate | the catch-all's 403 | the same | the same |
   | Routes around the gate via the bridge: internet, the Mac, the Mac's `localhost` through gvproxy | nothing out | nothing out | no bridge: the dev VM has only `tun0` |
   | Another env's gate and dev container, the vault | nothing arrives | nothing arrives | not reachable |
   | A spoofed SYN in a frame to the bridge | nothing out | nothing out | the pump drops it |
   | An ARP reply claiming the gate's address | ignored | ignored | not applicable |
   | An IPv6 router advertisement | **taken by the gate and by podman's namespace** | **the same** (sent as a frame) | the pump drops it |

   What holds, and whose it is:
   - The gate doesn't forward (`ip_forward = 0`). On Apple `tun_link` refuses to start
     otherwise [V]; on podman it is the kernel's default in a new namespace, and nothing of
     umpio's checks it [V].
   - netavark turns IPv4 forwarding off on `--internal` bridges (`forwarding = 0` on each,
     though `all` is 1), so a packet the dev routes to the bridge goes nowhere. That is
     podman's rule, not umpio's [V].
   - On Apple the pump writes only IPv4 packets from the dev's address into the gate's tun
     (`frame::ipv4_from`) [V], so no IPv6 and no spoofed source reaches the gate.

   What fails: the gate's internal interface and podman's rootless namespace both accept
   router advertisements, because neither forwards IPv6. After one RA, the gate has an IPv6
   default route via the dev container. The namespace that holds every env's bridge and the
   vault's network gets an address and a default route via it too. No traffic followed: the
   namespace forwards no IPv6, and this VM has no IPv6 route out. But a Docker env can put
   itself in the gate's IPv6 path. The gate dials IPv4 addresses first [V, `upstream.rs`], so
   that path carries only what falls back to IPv6. TLS to upstreams still verifies, so the
   damage would be dropped connections and what the dev container learns from them, plus the
   content of any plain-HTTP upstream [I]. Today's envs can't send an RA, because they have
   no raw sockets.

   Fixes before Docker ships on podman:
   - the gate sets `accept_ra = 0` (and `disable_ipv6 = 1`) on its internal interface at
     start, beside the forwarding check, and checks `ip_forward` on podman as `tun_link` does;
   - podman's namespace needs the same on each env's bridge at every `up`
     (`podman unshare --rootless-netns sysctl`), because the namespace is made anew whenever
     no container runs. Or podman envs move to the tun link Apple uses: the dev container
     with no network and only the pump to its gate. That removes the dev's layer 2 reach
     altogether and gives both runtimes one path.

   **Chosen, 2026-12-17: podman envs move to the tun link.** A spike in umpio's VM checked
   it before the build. Its scripts are `scripts/spike2.sh`, `spike3.sh` and
   `spikeimg/tunpump.c`. A C pump attaching each tun joined a dev container with no network
   to a crun peer standing in for the gate, over a unix socket on a shared volume:
   - gVisor creates the tun, but refuses the ioctls that `shared::tun` uses to configure it
     (`SIOCSIFADDR`, `SIOCSIFFLAGS`: "Not a tty"). Netlink works (`ip addr`, `ip link`,
     `ip route` from iproute2). The dev end has to configure tun0 over netlink, which Apple's
     kernel takes too, so that stays one code path.
   - The dev end can connect to the gate's socket on a volume it mounts read-only, under
     gVisor with runsc `--host-uds=open` and under crun. The gate listens and owns the volume,
     and the dev end can't write to it. No joiner process is needed on podman.
   - Throughput over the link, measured with iperf3 (dev to peer / peer to dev):

     | Dev container | Link at MTU 1400 | Link at MTU 65000 | Bridge |
     |---|---|---|---|
     | gVisor | 566 / 498 Mbit/s | 10.5 / 11.9 Gbit/s | 38.6 / 37.0 Gbit/s |
     | crun | 6.90 / 6.86 Gbit/s | 19.3 / 19.7 Gbit/s | 46.6 / 46.2 Gbit/s |

     The link is a local socket rather than a wire, so podman's MTU should be large. Traffic
     from inner containers arrives at docker0's MTU unless Docker's `mtu` is raised to match
     [I].
   - SELinux: `container_t` and `container_init_t` can't open `/dev/net/tun`
     (`tun_tap_device_t`), but `container_engine_t` can. gVisor containers already run with
     `label=disable`. The crun gate and crun dev containers would need `container_engine_t`,
     which is looser, or a policy module of umpio's. umpio's VM can install such a module
     (`machine.rs`), but a Linux host can't without root. The boolean that would allow it,
     `container_use_devices`, opens every device to every container.
   - Not run: Docker inside over the link on podman. It works on Apple, and NAT out of tun0 is
     the same netfilter path as out of eth0.

   Side finding: the gate's lookups fail whole when the AAAA query gets SERVFAIL (musl's
   resolver), which this Mac's DNS through gvproxy returned for every name during the run.
   Every podman env lost egress until then. The gate should take the A answer when AAAA fails.
4. **gVisor, a file-backed tmpfs** for `/var/lib/docker` through a mount hint
   (`dev.gvisor.spec.mount.<name>.type`), filestore on the env's volume: RAM used by a 5 GB
   pull against the plain tmpfs; an unclean VM stop, then the next `up` (gvisor#17785).
5. **gVisor, containerd's content store on the volume** with snapshots on tmpfs (Docker 29):
   after a restart, does `docker run` unpack from the kept blobs or fail on a missing
   snapshot; time against a fresh pull of petclinic's images.
6. **gVisor, overlay on the volume** at the first release carrying #15751's fix: the basic
   tests, `apt-get upgrade` of libc6 in an inner container (#15569's trigger), a 68-layer
   image.
   **Result, 2026-12-17 (experiments 4 to 6 in one run): overlay on the volume works, but
   one open gVisor bug can kill the env.** The env `dockn` ran on podman with gVisor, runsc
   `release-20261214.0` (which carries #15571, the fix for #15569), and Docker 29.10.2. Its
   store was the env's `docker` volume at `/var/lib/docker`, mounted from the host over 9p.
   Scripts: `scripts/exp6*.sh`.

   | Check | Result |
   |---|---|
   | Driver Docker chose on the volume | `overlay2` (a store made by Docker 26), and `overlayfs` through containerd's snapshotter on a fresh 29 store [M] |
   | Basic tests: compose, a published port | pass. The two HTTPS tests failed only on the gate's 403: the env didn't allow the host [M] |
   | #15569's trigger: reinstalling libc6 and libcap2 in an inner container | passes, on both stores [M] |
   | 70 layers: build and run | pass, on both stores [M] |
   | Clean stop, then `up` | all 5 images kept; they run and compose up with `--pull never` [M] |
   | Dev container killed (SIGKILL), then `up` | images kept. dockerd starts only once stale pid files are deleted: `/run` in the dev container persists on the root, so `sandbox dockerd` must clear `/run/docker` and `/run/containerd` (dind's entrypoint does) [M] |
   | Sentry memory pulling and unpacking 1.7 GB (mysql 8.4, postgres 17) | 120 to 250 MB. The tmpfs store held the images themselves in RAM: petclinic's took 1.3 GB [M] |
   | #15751's trigger: `touch /a && ln /a /b`, then `rename("/a", "/b")` in an inner container | **sentry panic, the whole env dies** ("unrecoverable overlayfs inconsistency: failed to create whiteout at origin after RenameAt: file exists"). Reproduced twice; the store was intact after each [M] |

   #15751 is open (last pushed 2026-12-15, waiting on review). Until a release carries the
   fix, any program in an inner container that renames one hard link onto another of the same
   file ends the env; #15569's thread reports BuildKit doing a link-then-rename [W].

   **The PR fixes it [M].** gVisor's own Bazel build (`//debian:gvisor-release-tar-bz2`,
   Bazel 9.3.3 in ubuntu:22.04, as its builder image) of `release-20261214.0` with the PR's
   diff (head `065fd06`) applied, installed for `dockn`:
   - both triggers rename as Linux does (both names left on one inode, exit 0), and the env
     keeps running;
   - the store from the earlier runs was kept (5 images, run and compose with no pull);
   - the basic tests 4/4, the libc6 and libcap2 reinstall, and 70 layers all pass. The apt
     build fails only on the CA wrapper (experiment 7).

   A `go`-branch build (`go build ./runsc` and `./runsc/cmd/sentry`) doesn't boot: its
   precompiled seccomp programs don't match the source ("inconsistent vars") [M].

   **Result, 2026-12-29: a stock release fixes it [M].** gVisor #18637 (Landlock ABI v2 and v3,
   merged 2026-12-18) carries the PR's hard-link no-op: in overlay's rename, two copied-up hard
   links to the same upper file are left as they are [W]. #15751 keeps only its permission
   check. On `release-20261229.0`, unchanged, beside umpio's runsc, with podman 6.2.1:
   - both triggers rename as Linux does, and the env keeps running;
   - the basic tests 4/4, the libc6 and libcap2 reinstall and 70 layers pass on a new store
     (`overlay2` on the volume);
   - after a stop and `up`, all 6 images are kept and run, and compose comes up, with no pull;
   - the apt build fails only on the CA wrapper (experiment 7).

   dockerd logs "add cg to OOM monitor" once per container: gVisor has no cgroup v1 memory
   files. Nothing failed with it. Scripts: `scripts/exp6-rel.sh`, `scripts/gvisor-rel.sh`;
   output: `results/exp6-rel-podman.out`.

   Experiment 4 (file-backed tmpfs) and 5 (content store on the volume) are fallbacks that
   still drop images, or the work of unpacking them, at every stop. With the fix released,
   neither needs to run.

7. **The CA in builds:** Found during experiment 6 [M]: the wrapper's read-only bind over
   `/etc/ssl/certs/ca-certificates.crt` fails any `apt-get install ca-certificates` in an inner
   container or build ("mv: cannot move 'ca-certificates.crt.new' to 'ca-certificates.crt':
   Device or resource busy"), so dpkg errors out, on every runtime. The bundle needs another
   way in, for example a file that `update-ca-certificates` picks up plus the variables, with
   the bind kept only for images without the package. Still to measure: a Dockerfile that runs `apt-get install ca-certificates`, one from
   `scratch`, one on UBI and one on Alpine, under the wrapper with and without the system
   bundle bind; whether an empty file appears in the built layer; whether BuildKit's executor
   runs the daemon's default runtime or `runc` from `PATH`.
8. **Named volumes on the gofer-backed volume** (gVisor): Postgres and MySQL data
   directories through a stop and start (`fsync`, `O_DIRECT`, file locks); a unix socket
   bound in a volume (#15569 notes `sun_path` length).
9. **Idle cost and the tools volume:** dockerd's and containerd's resident memory idle, per
   runtime; the time from the socket's first connection to an answer; the tools image's and
   each env's tools volume's size with Docker in it; twenty Docker envs started at once.
10. **Ports from inner containers to this machine:** a published port reached from the Mac
    through the watcher's forward, on each runtime; a compose stack with 30 published ports
    against the 256-port cap.
11. **Sysbox restarted under running envs** (the unattended-upgrade case [M]): what `doctor`
    can see of it, and whether `up` can tell a wiped `/var/lib/sysbox` from a healthy one and
    restart the env and the vault with one line. Then the same with `/var/lib/docker` on a
    named volume instead of Sysbox's own folder.
12. **Docker Desktop's ECI,** if a Business licence turns up: the whole of phase 2's e2e.
13. **Rosetta on Apple's `container`,** for the record only: `--rosetta` on the dev VM, then
    an amd64 image in an inner container.
14. **Registry redirects:** a pull of a large image from each preset's registry with only the
    preset on, counting the redirect targets seen over a day, and a layer that takes longer
    than the permit's ten minutes.
