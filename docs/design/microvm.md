# MicroVMs for dev containers

A design note: what is known on 2026-12-30 about running each env's dev container in a microVM,
and the experiments to run once Docker inside an env has shipped. Nothing here is in the tree.
The research behind it (Kata Containers, krun, nested virtualization by host, with sources) is
`proto/docker-inside/kata.md` on the branch `proto/docker-inside`.

## Where umpio stands

- **Apple's `container` (macOS 26 and later)** already gives every container its own VM, on
  M1 and M2 too, since it needs no nested virtualization. Setup prefers it where it runs.
- **Everywhere else** a dev container runs on gVisor: in umpio's podman VM on macOS and
  Windows, on the host's kernel on Linux. Under Docker, Sysbox gives it a user namespace.
- **The network already fits a VM.** A dev container has no network card on any runtime; its
  one link is a socket to its gate, which in a VM becomes vsock, as on Apple today.

## What a microVM would gain

- A hardware boundary (KVM) instead of a kernel in user space.
- A real Linux kernel: Docker inside without runsc's raw and packet socket flags, iptables, and
  none of gVisor's gaps (the loopback podman's `--network none` leaves down, `O_NOFOLLOW` with
  `O_DIRECTORY`, mounts the env can't see).
- Resource limits that work; rootless runsc drops them.
- CPU-bound work at near native speed: gVisor is about 1.6 times slower for `cargo build` and
  `yarn install` ([how it works](../how-it-works.md)).

## What blocks it

- **krun has no `exec`.** crun's libkrun handler refuses `podman exec`, and umpio's control
  plane is exec: provisioning, ports, shares, mounts, terminals, pulls, the idle check. The
  request (containers/crun#2090) is open; working exec servers exist only in forks. libkrun 2
  was released in December 2026, and crun doesn't use its ABI yet.
- **Kata doesn't run under podman.** It ships only a containerd shim, which podman declined to
  support, and it needs a rootful shim and virtiofsd: envs would lose their own user ID ranges.
- **Nested virtualization** is needed inside umpio's podman VM. It works on M3 and later with
  macOS 15 and podman 5.6 or later on libkrun, and on Windows 11 x86-64 under WSL2. It is
  missing on M1 and M2 under podman, Windows on ARM, podman's Hyper-V machines and many cloud
  VMs, where gVisor has to stay.
- **virtio-fs is slow for small files:** libkrun measures 10 to 30 times a guest tmpfs for
  metadata. Apple avoids it with a disk image per volume.

## Direction

A third isolation value, `isolation = "vm"`, on krun in the podman flavour, beside `gvisor` and
`container`, once crun ships exec. gVisor stays the default where the host can't virtualize.
Apple's `container` stays as it is. Building umpio's own VM layer on libkrun, with an exec agent
of its own over vsock, is the fallback if krun's exec stalls: it avoids the wait but makes umpio
own image unpacking, disk-image volumes and lifecycle, a runtime of its own.

## Experiments

Each settles one question; run them on an M3 or later Mac (umpio's VM has nesting there) and on
a Linux host with KVM.

1. **exec.** On crun built against libkrun 2 (or the fork's exec server), every way umpio
   execs: `-i` with stdin streamed, a PTY session held past its viewer (`sandbox pty`), long
   relays (`sandbox relay`, `live-watch`, `live-apply`, the FUSE client), exit codes, and
   output read as it comes.
2. **The tun link over vsock.** krun maps a guest vsock port to the gate's socket in the
   `link` volume, a unix socket virtio-fs can't carry. TSI, libkrun's implicit networking,
   must be off, so the gate stays the only way out.
3. **Volumes.** Ownership over virtio-fs: the dev user distinct from root, `chown` to another
   ID (one report says EPERM). Speed against gVisor for `git status`, `yarn install` and
   `cargo build` on the workspace volume, and with a disk image per volume instead.
4. **`sudo = false`.** `no-new-privileges` and `--user` applied inside the guest by libkrun's
   init, not to the VMM; the self-test's `no_root` must pass.
5. **Docker inside** on libkrunfw's kernel: bridges, netfilter, overlayfs, and the store on a
   block volume.
6. **Served mounts.** Whether mount propagation reaches the guest; if not, the FUSE client in
   the dev container (`Place::Dev`), as on Apple and Sysbox.
7. **Nesting in umpio's VM.** `/dev/kvm` present and open to the rootless user on M3 and later;
   how setup and `doctor` detect it, and fall back to gVisor where it's missing.
8. **Cost.** Boot time, memory per env, and a default VM size, as Apple's dev memory has.
9. **Kata on a Linux host with Docker,** through `[resources] oci_runtime`: whether it can
   carry the tun link at all, or the combination is refused.
10. **Apple.** Whether a newer `container` lets umpio enforce `sudo = false`, and the state of
    apple/container#2162 and #2656.

## To watch

containers/crun#2090 (exec for krun), libkrun's releases, podman's stance on Kata's shim, and
Apple's `container` releases.
