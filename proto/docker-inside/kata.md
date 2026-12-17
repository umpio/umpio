# Kata Containers, krun and other microVM runtimes in place of gVisor

Research note, 2026-12-16. Nothing was changed or started for it: the repo was read, the web was
searched, and this Mac was asked only host-side questions (`sysctl`, `ps`, `--version`).

Each claim is marked **[V]** (verified in umpio's code, or observed on this machine, with the
place), **[W]** (from the web, with the URL) or **[I]** (inference, to be settled by an
experiment in the last section).

## Summary

Neither Kata nor krun can replace gVisor in umpio today, and the reason is the same for both:
each breaks something umpio's architecture stands on, before performance or security is even
weighed.

- **Kata does not run under podman.** Kata 2 and later ship only a containerd shim, podman only
  drives runc-style runtime binaries, and both projects closed the gap as not planned. Kata also
  needs a rootful shim and virtiofsd. umpio's main runtime is rootless podman with a user ID
  range per env.
- **krun (crun's libkrun handler) runs under podman but has no `exec`.** The handler refuses
  `podman exec` outright, and the upstream issue is still open. umpio's control plane, port
  forwards, shares, mounts, terminals, pulls and idle check are all `exec`.
- **Nested virtualization is no longer the blocker on Macs.** umpio's podman VM on this machine
  (M4 Pro) already runs with krunkit's `--nested`. It remains a blocker on M1 and M2 Macs,
  Windows on ARM, podman's Hyper-V provider, Docker Desktop and OrbStack.
- **Kata would not make Docker inside an env simple either.** Its documented recipe has the same
  storage problem as gVisor's (overlayfs can't sit on virtio-fs), solved with a tmpfs or a
  loop-mounted image file.

The recommendation, at the end, is to keep gVisor, treat Apple's `container` as umpio's
VM-per-container answer on macOS, and watch krun's exec work, which is the one development that
would change this.

## 1. Where it can run

### What each candidate needs

| candidate | container engine | needs | rootless |
| --- | --- | --- | --- |
| Kata (QEMU, Cloud Hypervisor, Dragonball, Firecracker) | containerd (nerdctl) or Docker, never podman | `/dev/kvm` | no: only the VMM can drop root |
| krun (crun + libkrun) | podman (`--runtime krun`) | `/dev/kvm`, libkrun and libkrunfw beside crun | runs under rootless podman |
| gVisor (today) | podman or Docker | nothing from the hardware | yes |

- Kata's own limits page says "Currently Kata Containers does not support Podman", and
  recommends containerd with nerdctl; Docker works through `--runtime io.containerd.kata.v2`.
  **[W]** <https://github.com/kata-containers/kata-containers/blob/main/docs/Limitations.md>
- Podman's maintainers closed shim v2 support as not planned in January 2025, for lack of
  people to maintain a second runtime interface, and pointed at krun and crun-vm.
  **[W]** <https://github.com/containers/podman/issues/24587>
- Kata's `rootless` setting makes only the VMM unprivileged: "rootless VMM still requires a
  rootful shim and virtiofsd", and rootless Docker or nerdctl with Kata fails with "could not
  create VMM user". The issue was closed as not supported in November 2026.
  **[W]** <https://github.com/kata-containers/kata-containers/issues/9425>
- Docker with Kata has been fragile: Docker 26 and 28 changed when the container's network is
  set up and Kata guests came up with only a loopback interface. The fix on Kata's side arrived
  as runtime-rs commits in April 2026, and the issue is now closed.
  **[W]** <https://github.com/kata-containers/kata-containers/issues/9340>,
  <https://github.com/moby/moby/issues/47626>
- krun is crun in another mode: crun sets up namespaces, the root filesystem and cgroups as
  usual, then hands the process to a libkrun microVM under KVM.
  **[W]** <https://github.com/containers/crun/blob/main/krun.1.md>
- Firecracker under Kata has no shared filesystem, no hotplug, and needs a devmapper
  thin-pool snapshotter that only containerd provides, so it fits umpio worst of the Kata
  hypervisors. Cloud Hypervisor supports aarch64, virtio-fs and hotplug.
  **[W]** <https://github.com/kata-containers/kata-containers/blob/main/docs/design/virtualization.md>

### Nested virtualization by host

| host | nested virtualization | source |
| --- | --- | --- |
| Mac, M3 or later, macOS 15 or later, podman machine on libkrun | yes, on by default since podman 5.6.0 | [W] below; [V] on this Mac |
| Mac, M1 or M2 | no, on any macOS | [W] |
| Mac, podman machine on applehv (vfkit) | vfkit has `--nested` from 0.6.0; whether podman passes it is disputed between sources | [W], unsettled |
| Mac, Apple's `container` | `--virtualization` on M3 or later, but the default kernel has KVM off, so a custom kernel is needed | [W] |
| Mac, Docker Desktop and OrbStack | no `/dev/kvm` reported; Lima with `vmType: vz` can expose it | [W] |
| Windows 11 x86-64, WSL2 | yes, `nestedVirtualization` defaults to true; an AMD regression after one 2026 update, and reports of a missing `/dev/kvm` on 24H2 | [W] |
| Windows 10, WSL2 | no with the current WSL | [W] |
| Windows on ARM, WSL2 | no: the guest kernel starts at EL1 | [W] |
| Windows, podman machine on Hyper-V | not enabled: podman doesn't set `ExposeVirtualizationExtensions` | [W] |
| Linux, bare metal | yes, KVM | |
| Linux, a cloud VM | only where the provider enables nesting | [I] |

- Hypervisor.framework's EL2 support (`hv_vm_config_set_el2_enabled`) arrived in macOS 15 and
  works only on M3 or later; M1 and M2 are excluded.
  **[W]** <https://github.com/utmapp/UTM/issues/8276>,
  <https://developer.apple.com/forums/thread/775546>
- Podman 5.6.0 (August 2025) turned nested virtualization on by default for libkrun machines on
  M3 or later with macOS 15 or later; the change (PR 25922) asks libkrun whether the host can,
  and needs krunkit 0.2.1 and libkrun 1.13.0.
  **[W]** <https://github.com/containers/podman/releases/tag/v5.6.0>,
  <https://github.com/containers/podman/pull/25922>
- On this machine (Apple M4 Pro, macOS 27.2.1, podman 6.2.1, krunkit 1.3.2), the running
  krunkit process for the `umpio` machine carries `--nested`. **[V]** (`ps axo args`, host
  side). That `/dev/kvm` exists in the VM and that the rootless `core` user may open it is
  **[I]**: the VM was in use and was not entered.
- umpio's minimum podman is 5.2.0 (`cli/src/setup.rs:40`) **[V]**, so a VM runtime would raise
  it to 5.6.0 on Macs. **[I]**
- Apple's `container` documents `--virtualization` for M3 or later; an M4 Pro user on 1.7.1
  found no `/dev/kvm` with the default kernel, and Apple's containerization README says KVM is
  off in the Kata kernel it downloads.
  **[W]** <https://github.com/apple/container/blob/1.0.0/docs/how-to.md>,
  <https://github.com/apple/container/issues/2532>
- WSL2: Windows 11 only, x86-64 only.
  **[W]** <https://www.boxofcables.dev/build-a-custom-wsl-2-kernel-in-2026/>,
  <https://github.com/microsoft/WSL/issues/41947>,
  <https://github.com/microsoft/WSL/issues/13262>,
  <https://github.com/microsoft/WSL/issues/40735>
- Podman's Hyper-V and applehv machines: one downstream issue read podman's stubbers and found
  no nested flag for either.
  **[W]** <https://github.com/projectbluefin/contribute/issues/646>
- OrbStack and Docker Desktop.
  **[W]** <https://github.com/sickcodes/Docker-OSX/issues/547>,
  <https://dev.to/terum/running-a-container-inside-a-non-privileged-microvm-on-an-apple-silicon-mac-145f>

### Where nesting isn't available

On a Mac without nesting (M1, M2) the VM-per-container boundary already exists without nesting:
Apple's `container` on macOS 26 makes every container a first-level VM
(`cli/src/machine.rs:75-90`, `cli/src/env.rs:2090-2121`) **[V]**. Elsewhere the alternatives are
the ones umpio has now: gVisor, which needs nothing from the hardware, or a plain container on
the VM's kernel.

## 2. What changes in umpio

Two paths are compared, because they differ in almost every row:

- **Kata** means a new engine for dev containers. Under podman it doesn't run, so in umpio's
  VM it would need a rootful containerd or Docker beside (or instead of) rootless podman,
  installed and kept up to date by `machine::prepare` (`cli/src/machine.rs:703-741`, which today
  unpacks one checked tarball) **[V]**. That is a fourth `Flavor`
  (`cli/src/runtime.rs:20`) or a second engine inside the podman flavour. **[I]**
- **krun** stays inside the podman flavour: `oci_runtime` already carries a runtime path, and
  `run_on_runtime` already creates such containers through `podman machine ssh`
  (`cli/src/runtime.rs:1517-1541`) **[V]**. It would be a third `Isolation` value beside
  `Gvisor` and `Container` (`cli/src/config/types.rs:1074-1089`). **[I]**

On a Linux host with Docker, Kata is already expressible without any change: `[resources]
oci_runtime` is passed to Docker as `--runtime` (`cli/src/env.rs:1953`,
`cli/src/runtime.rs:1454-1457`), which is how SECURITY.md documents gVisor under Docker
(`SECURITY.md:360-362`) **[V]**. `oci_runtime = "io.containerd.kata.v2"` should work the same
way. **[I]**

| feature | today (gVisor) | Kata (containerd or Docker) | krun (podman) |
| --- | --- | --- | --- |
| env network to the gate | podman `--internal` network, gate as resolver and route (`runtime.rs:1225-1254`, `env.rs:1970-1972`) [V] | The engine's veth is joined to a tap in the guest; an internal bridge should behave the same. Docker's network setup broke Kata twice. [W][I] | TSI proxies guest sockets through the VMM inside the container's network namespace, so the internal network still bounds it; raw sockets fail, and listening on UDP is unsupported. passt or tap are the alternatives. [W][I] |
| `exec` | 45 call sites in 19 files [V] | works: the shim asks the agent in the guest [I] | **refused**: "the handler does not support exec" [W] |
| volumes | gofer mounts; `--overlay2=none` so the root layer persists (`machine.rs:328-334`) [V] | virtio-fs through a rootful virtiofsd [W] | libkrun's built-in virtio-fs; ownership is seen as the VMM's user [W] |
| served mounts | FUSE client in a helper, mounts passed in by propagation (`mounts.rs:57-77`) [V] | propagation into the guest doesn't work, so the client moves into the dev container, as on Apple and Sysbox [W][I] | same as Kata [I] |
| live shares | relay over `exec` [V] | unchanged [I] | blocked by `exec` |
| `sudo = false` | `no-new-privileges` (`env.rs:2027-2034`) [V] | the agent should apply it in the guest [I] | not enforceable: the flag lands on the VMM, and `--user` is ignored [W][I] |
| self-test | runs inside over `exec` [V] | unchanged [I] | blocked by `exec` |
| resource limits | dropped with a warning (`env.rs:1965-1975`) [V] | limits size the VM: 2048 MiB base plus the limit [W] | `krun.ram_mib` defaults to the memory limit or 1024 MiB, at most 16 vCPUs [W] |
| idle stop | reads `/proc` over `exec` (`idle.rs:25-68`) [V] | unchanged [I] | blocked by `exec` |
| export/import | tools containers in the env's ID range (`env.rs:146-148`) [V] | the env loses its ID range under a rootful engine [I] | unchanged if ownership survives virtio-fs [I] |
| Docker inside | recipe, tmpfs store (`env.rs:2004-2007`) [V] | recipe: tmpfs or loop-mounted image for the store [W] | unknown: depends on libkrunfw's kernel [I] |
| image handling | one pinned tarball, sha512-checked (`machine.rs:31-34`) [V] | Kata's static bundle: shim, VMM, guest kernel and image [I] | libkrun and libkrunfw libraries where crun finds them [I] |

### Notes on the rows

**`exec`.** crun's krun handler gained an exec hook in 2023 only so that it could refuse:
before that, `podman exec` started the process in the container's namespaces on the host
kernel, outside the VM. crun 1.28 answers "the handler does not support exec".
**[W]** <https://github.com/containers/crun/issues/1098>. The request to support it (crun
2090, opened May 2026) is open as of October 2026; working prototypes exist (an exec server
in libkrun's init over vsock, enabled by a `krun.exec=1` annotation), but only in forks, and
they target libkrun 2.0, whose API is unreleased and "may change before a stable release".
**[W]** <https://github.com/containers/crun/issues/2090>,
<https://github.com/libkrun/libkrun/issues/905>. Health checks and stop signals have the same
gap. **[W]** (libkrun 905). umpio cannot work around this: policy and secrets reach the gate
and vault only through `exec` (those could stay plain containers), but ports, shares, mounts,
terminals, provisioning and the idle check all `exec` into the dev container itself
(`cli/src/runtime.rs:1604-1660`, `cli/src/mounts.rs:110-116`, `cli/src/idle.rs`). **[V]**

**Volumes and file I/O.** Every volume of a Kata or krun dev container reaches the guest over
virtio-fs. libkrun measures its virtio-fs root at 10 to 30 times slower than a guest tmpfs for
small-file metadata, with write-through writes; a user reached about 35% of host small-file
speed after enabling writeback caching.
**[W]** <https://github.com/libkrun/libkrun/issues/924>, crun 2090. Under krun the guest's root
is the namespace user from virtio-fs's side: `--user` is ignored and `chown` to another ID
fails with EPERM in one report.
**[W]** <https://github.com/libkrun/libkrun/issues/123>,
<https://github.com/maxhbr/myconfig/pull/84>. umpio's dev container depends on a dev user
distinct from root and on files owned by each (`SECURITY.md:365-372`) **[V]**, so this alone
needs an experiment. Apple's `container` avoids the problem because a volume there is a block
device with its own filesystem (CLAUDE.md, the Apple notes; `cli/src/env.rs:697-708`) **[V]**.

**Served mounts.** Kata gives its bind mounts private propagation, so a mount made in a
volume's folder after the container started never appears in the guest.
**[W]** <https://github.com/kata-containers/kata-containers/issues/10502>,
<https://github.com/kata-containers/kata-containers/pull/14111>. umpio's helper depends on
exactly that propagation (`rshared` in the helper, `rslave` in the env,
`cli/src/env.rs:1906-1932`) **[V]**. The fix is the one Apple and Sysbox already use:
`Place::Dev`, the FUSE client in the dev container with `SYS_ADMIN` and `/dev/fuse`
(`cli/src/mounts.rs:69-76`, `cli/src/env.rs:1991-1997`) **[V]**. The gVisor workarounds
(`O_NOFOLLOW` with `O_DIRECTORY`, the dentry cache flag, a helper that prunes because the env
sees no mounts) would become unnecessary but harmless. **[I]**

**`sudo = false`.** Apple's `container` can't enforce it today and umpio refuses the
combination (`cli/src/env.rs:2043-2063`) **[V]**. krun would join Apple: guest processes are
started by libkrun's init, not by crun. **[I]** Kata's agent receives the OCI spec and should
apply `noNewPrivileges` in the guest, which was not verified. **[I]**

**Resource limits.** This is a real gain over gVisor, where rootless runsc can't make cgroups
and umpio drops the limits (`cli/src/machine.rs:328`, `cli/src/env.rs:1965`) **[V]**. A VM has
a fixed size, so the limit becomes a required setting with a default, as `APPLE_DEV_MEMORY` is
on Apple (`cli/src/env.rs:2112-2117`) **[V]**. Kata adds the container's limit to a 2048 MiB
base by hotplug. **[W]** <https://github.com/kata-containers/kata-containers/issues/6533>

**Docker inside.** Kata's own how-to says `/var/lib/docker` can't be on virtio-fs, because
overlayfs won't take it as a backing filesystem, and gives two workarounds: a memory-backed
volume, or an ext4 image file loop-mounted there. Its examples are privileged; without
privilege the reported recipe is `SYS_ADMIN` and `NET_ADMIN`, with `/sys/fs/cgroup` and
`/proc/sys` remounted writable. Plain `docker run --runtime kata --privileged` fails on device
nodes.
**[W]** <https://kata-containers.github.io/kata-containers/how-to/how-to-run-docker-with-kata/>,
<https://www.hairizuan.com/docker-in-docker-on-gitlab-runners-without-privileged-trying-kata-containers/>,
<https://github.com/kata-containers/kata-containers/issues/10666>. Against gVisor's recipe
(`--net-raw --allow-packet-socket-write`, `--iptables=false`, tmpfs store;
**[W]** <https://gvisor.dev/docs/tutorials/docker-in-gvisor/>) Kata gains real iptables, a
current kernel and a store that can persist in an image file, and keeps the storage
workaround. Whether libkrunfw's kernel has the bridge, netfilter and overlayfs that dockerd
needs was not found. **[I]**

## 3. Cost

umpio's own measurements are the only build numbers for its setup: gVisor is about 1.6 times
slower than a plain container in the podman VM (`yarn install` 4.6 s against 3.1 s, `cargo
build` 36 s against 21 s; `docs/how-it-works.md:107-115`) **[V]**. No source measured Kata or
krun inside a nested VM on Apple silicon, so the bottom row is the gap.

| measure | plain (runc/crun) | gVisor | Kata | source |
| --- | --- | --- | --- | --- |
| cold start, median | 0.61 s | 0.61 s | 4.60 s (QEMU) | [W] computingforgeeks |
| cold start | 0.57 s | 0.68 s | about 1.9 s (Dragonball) | [W] arXiv 2501.04580 |
| host memory per idle sandbox | 5.3 MiB | 30.9 MiB | 179.9 MiB (QEMU) | [W] computingforgeeks |
| memory overhead | | 14 MB | 143 MB | [W] MASCOTS 2020 |
| fixed overhead budgeted per pod | | | 320 Mi (QEMU), 130 Mi (Cloud Hypervisor) | [W] Kata virtio-fs how-to |
| sequential write | 1× | equal to runc with fsync | about half over virtio-fs | [W] computingforgeeks |
| random I/O | 1× | 4× slower | 84× slower in one test, faster than runc in another | [W] two benchmarks, conflicting |
| a multi-service start-up | 1× | | 1.55× (QEMU, virtio-fs) | [W] Torino thesis |
| CPU and memory throughput | 1× | about 1× | about 1× | [W] bikramgupta |
| build in umpio's VM | 1× | 1.6× | not measured, nested | [V], [I] |

Sources: <https://computingforgeeks.com/gvisor-vs-kata-containers-vs-runc/>,
<https://arxiv.org/pdf/2501.04580>,
<https://cristian.kleinlabs.eu/publications/mascots2020_container_runtime_security.pdf>,
<https://github.com/kata-containers/kata-containers/blob/main/docs/how-to/how-to-use-virtio-fs-with-kata.md>,
<https://github.com/bikramgupta/container-runtime-benchmarks>,
<https://webthesis.biblio.polito.it/18661/1/tesi.pdf>.

Three things follow for umpio.

- **Memory.** A Kata guest starts at 2048 MiB and its page cache is charged to the host, so
  real overhead under I/O can reach the whole base (Kata issue 6533) **[W]**. umpio's VM holds
  every env; on this machine it has 24 GiB (`ps`, `--memory 24576`) **[V]**, and `machine.rs`
  sizes it from half the host's RAM (`cli/src/machine.rs:300-309`, `415-420`) **[V]**. A dozen
  running envs fit under gVisor and would not as 2 GiB VMs. **[I]**
- **File I/O.** A dev sandbox's workload is small-file metadata (`node_modules`, `target/`,
  `git status`), which is virtio-fs's weak case and the one libkrun measured at 10 to 30 times
  slower than tmpfs. It is plausible that a build on a virtio-fs volume in a nested guest is
  slower than gVisor's 1.6 times, not faster. **[I]**
- **Nesting.** Every guest exit of a nested VM is handled twice, which costs most on I/O.
  Apple's implementation is described as nVHE only, and one report needed a kernel parameter
  to avoid stalled virtio interrupts on arm64 guests from Linux 6.19; umpio's VM runs 7.2.
  **[W]** <https://ratatoskr.run/qemu-devel/2026/03/14435050/t>,
  <https://github.com/agent-substrate/substrate/blob/main/docs/dev/microvm-local.md>

## 4. Security

| boundary | what the sandbox attacks | what an escape lands in | then, to reach the vault |
| --- | --- | --- | --- |
| gVisor in umpio's VM | the sentry (a kernel written in Go), then its filtered host system calls (50 to 84 of 400) | umpio's VM, as the env's unprivileged IDs (`SECURITY.md:374`) [V] | one VM kernel exploit |
| plain container in umpio's VM | the VM's kernel, directly | the VM | none: the same exploit |
| krun in umpio's VM | the guest kernel, then libkrun's VMM and the VM's KVM | the VMM process, which crun keeps in the container's namespaces and ID range [W][I] | one VM kernel exploit |
| Kata in umpio's VM | the guest kernel, then the VMM, virtiofsd and the VM's KVM | a rootful shim's side of the VM, unless the VMM runs rootless [W][I] | none or little: it is already root's side |
| Apple's `container` | the guest kernel, then Apple's Virtualization framework | the Mac, as your user [I] | the vault is another VM: another escape, or its published socket [I] |

- The system call counts and the escape chains are from
  **[W]** <https://arxiv.org/pdf/2606.08433>,
  <https://bex.co/blog/2026/09/22/gvisor-vs-kata-vs-firecracker-agent-sandbox-isolation>,
  <https://miget.com/blog/gvisor-vs-kata-containers>. The last declines to call either more
  secure, and gVisor's known escapes are few (one or three, depending on the source).
- The small Rust VMMs lost their clean record in 2026: Firecracker's first escape-class CVEs
  (CVE-2026-5747, CVE-2026-1386) and Cloud Hypervisor's (CVE-2026-45782). **[W]** (bex.co)
- libkrun states its own limit: "both the guest and the VMM pertain to the same security
  context", a virtio-fs share is not a confinement boundary (issue 329 shows a guest kernel
  reaching outside the shared directory), and TSI puts the guest in the VMM's network context.
  The embedder must confine the VMM with the host's own means.
  **[W]** <https://github.com/libkrun/libkrun>,
  <https://github.com/containers/libkrun/issues/329>. Under crun that confinement is the plain
  container around it, so krun's boundary is a VM in front of what `isolation = "container"`
  is today. **[I]**
- A VM runtime inside umpio's VM adds the VM kernel's KVM, and Apple's two-year-old nested
  mode under it, to what code in the sandbox can reach. gVisor adds neither. **[I]**
- With Kata the guest kernel and guest image join the trusted base and must be patched with
  it: an unpatched guest kernel is the first step of the chain. **[W]** (bex.co). Today the
  pinned base is one gVisor release (`cli/src/machine.rs:31-32`). **[V]**

In short: a hardware boundary is the stronger single layer, and SECURITY.md already says so
for Apple (`SECURITY.md:379`) **[V]**. Inside umpio's VM, though, the question is what the
escape lands beside. gVisor and krun both land unprivileged, one kernel exploit away from the
vault and the other envs; rootful Kata lands worse than gVisor does. None of the three
removes the fact that the vault shares the VM. Only a VM per container does, which is Apple's
row. **[I]**

## 5. The runtime matrix and the parity rule

| runtime row | Kata replaces gVisor | Kata beside gVisor | not adopted | krun instead of Kata |
| --- | --- | --- | --- | --- |
| podman in umpio's VM, Mac M3 or later | needs a rootful second engine in the VM; the env's ID range goes | three isolations to keep at parity, two engines | as now | fits podman, blocked by `exec` |
| podman in umpio's VM, Mac M1 or M2 | row dropped, or plain containers only | gVisor stays | as now | row dropped, or plain only |
| podman in umpio's VM, Windows 11 x86-64 on WSL2 | possible, fragile | gVisor stays | as now | possible once `exec` lands |
| podman, Windows on ARM or Hyper-V | row dropped, or plain only | gVisor stays | as now | row dropped, or plain only |
| podman, Linux, rootless | impossible: Kata is neither podman's nor rootless | gVisor stays; Kata only through Docker | as now | fits, blocked by `exec`; needs KVM |
| Docker, plain or Sysbox | unchanged; Kata as `oci_runtime` on a Linux host | same | as now; expressible already | no krun for Docker |
| Docker Desktop, OrbStack | unchanged: no KVM inside | same | as now | same |
| Apple's `container` | unchanged | unchanged | as now | unchanged |

**Replacing gVisor with Kata** fails the parity rule on its own terms. The podman rows either
lose their boundary (M1, M2, Windows on ARM, Hyper-V, Linux without KVM fall back to plain
containers) or lose podman. Linux with rootless podman, umpio's simplest row, can't have Kata
at all. **[I]** from section 1.

**Kata beside gVisor** keeps every row but makes the rule more expensive: every feature
would have to work on gVisor, Kata and plain containers under podman, and Kata's half needs
its own engine. The Docker-inside prototype shows what a third variant costs
(`cli/src/env.rs:1946-2017` has a branch per variant) **[V]**, and Kata would not remove
gVisor's branch.

**krun changes the answer in principle, not yet in practice.** It is the only candidate that
fits what umpio is: podman, rootless, an OCI runtime path, the same libkrun family as the VM,
and nested virtualization that podman already turns on. Once `exec` works, krun could replace
gVisor on rows with KVM and make memory and CPU limits real. Three things would still stand
in the way: rows without KVM need gVisor or lose their boundary, `sudo = false` would join
Apple's refusal, and virtio-fs may be slower than gVisor for builds. So even then it is
"beside" before it is "instead". **[I]**

**Apple's `container` is already the Kata row on a Mac.** It is a VM per container with a
real kernel (Apple's default kernel comes from the Kata project **[W]**
<https://github.com/apple/containerization>), block-device volumes, a vault in a VM of its
own, and it needs no nesting, so it covers M1 and M2. Docker inside works there with small
changes (the prototype, `cli/src/env.rs:1898-1903`) **[V]**. Its costs are the ones umpio has
already paid for: the tun link and the watcher's relays.

## Recommendation

1. **Don't adopt Kata**, neither instead of gVisor nor beside it. It can't run under podman,
   can't run rootless, would put a second engine and a larger trusted base into umpio's VM,
   costs about 2 GiB and seconds per env, and still needs a storage workaround for Docker
   inside. Document `oci_runtime = "io.containerd.kata.v2"` for Linux hosts with Docker only if
   experiment 6 passes; it needs no code.
2. **Keep gVisor as the podman default**, because it is the only boundary that works on every
   podman row with no hardware requirement. Spend the effort on its Docker-inside recipe
   instead: the open problem there is a store that survives a stop (experiment 4).
3. **Treat Apple's `container` as the VM-per-container option on macOS**, and say so where
   `isolation` is explained. It gives what Kata would, including for the vault.
4. **Watch krun, and prototype it when crun 2090 lands in a release.** It is the only path to
   a hardware boundary inside the podman rows. Until `exec` works there is nothing to build.
5. If Docker inside under gVisor stays too awkward to ship, the parity rule's own remedy is
   narrower than replacing gVisor: drop the combination (Docker inside is refused under
   gVisor, with the command that switches the env to `isolation = "container"` or to Apple's
   `container`), which costs one line of honesty, not a runtime.

## Experiments that would settle what is [I]

Each is small, and none was run, because umpio's VM was in use.

| # | experiment | settles |
| --- | --- | --- |
| 1 | In umpio's VM: `ls -l /dev/kvm`, and open it as `core` and from a container in an env's ID range. Repeat on an M3 and on Windows 11 WSL2. | Whether nesting really reaches rootless containers on each row. |
| 2 | Install libkrun and libkrunfw in a scratch podman machine, then `podman --runtime krun run` umpio's dev image with an env's `--uidmap`, internal network and volumes. | Whether krun starts under umpio's spec at all; file ownership over virtio-fs; whether the self-test's raw-IP and DNS checks pass under TSI; what `exec` answers on that crun. |
| 3 | In that container: the three builds of `docs/how-it-works.md` (`yarn install`, `vite build`, `cargo build`) on a volume, and time to first prompt. | The missing cost row: nested virtio-fs against gVisor's 1.6 times. |
| 4 | Under gVisor: dockerd with `--feature containerd-snapshotter=false` and the `fuse-overlayfs` or `vfs` driver, or the `native` snapshotter, on the env's volume. | Whether gVisor's Docker store can persist, which removes the main reason to look past gVisor. |
| 5 | In the krun container, and in Kata under rootful nerdctl in a scratch VM: start dockerd, with the store on a loop-mounted ext4 file. | Whether libkrunfw's kernel can run Docker at all, and what Kata's recipe really needs. |
| 6 | On a Linux host: Docker 28 or later with Kata registered, an env with `oci_runtime = "io.containerd.kata.v2"`, then `umpio up`, the self-test, a share, a mount, `sudo = false`. | Whether the existing escape hatch works for Kata, including the internal network after Docker's changes and `no-new-privileges` in the guest. |
| 7 | With one of the crun 2090 prototypes (`krun.exec=1`): `umpio up` end to end, a port forward, a terminal, idle stop. | Whether exec through a vsock server carries umpio's streams (stdin, exit codes, `-u`, `-w`, many at once). |
| 8 | Memory of ten idle envs under gVisor, krun and Apple's `container` on one Mac. | The per-env memory row for umpio's real image, and how many envs a 16 GiB Mac holds. |
