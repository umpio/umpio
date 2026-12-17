#!/bin/bash
# In umpio's VM: the Bazel-built gVisor (release-20261214.0 + PR #15751) from the build volume
# into /usr/local/lib/gvisor-pr15751, and dockn's wrapper pointed at it.
set -e
m=$(podman volume inspect -f '{{.Mountpoint}}' umpio-dev-spike-gvisor)
D=/usr/local/lib/gvisor-pr15751
sudo rm -rf "$D"; sudo mkdir -p "$D"
sudo tar xjf "$m/gvisor.tar.bz2" -C "$D"
"$D/runsc" --version | head -1
ls "$D" "$D/gvisor-bin" | tr '\n' ' '; echo
W=/usr/local/lib/gvisor-20261214.0/umpio-runsc-docker
sudo sed -i "s|exec /usr/local/lib/gvisor-[^ ]*/runsc|exec $D/runsc|" "$W"
tail -1 "$W" | cut -c1-80
podman stop -t 0 umpio-dev-dockn >/dev/null 2>&1 || true
sudo rm -f /tmp/runsc-panic-dockn.log
