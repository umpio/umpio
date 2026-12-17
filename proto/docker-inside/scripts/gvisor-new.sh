#!/bin/bash
# In umpio's VM: gVisor release-20261214.0 in a folder of its own, beside the one umpio's envs
# use, and a Docker-env wrapper for it with the same flags as umpio-runsc-docker.
set -euo pipefail
R=20261214.0
D=/usr/local/lib/gvisor-$R
if ! "$D/runsc" --version 2>/dev/null | grep -q "release-$R"; then
  t=$(mktemp -d); cd "$t"
  u=https://storage.googleapis.com/gvisor/releases/release/$R/$(uname -m)
  curl -fsSLO "$u/gvisor.tar.bz2"; curl -fsSLO "$u/gvisor.tar.bz2.sha512"
  sha512sum -c gvisor.tar.bz2.sha512
  sudo mkdir -p "$D"; sudo tar xjf gvisor.tar.bz2 -C "$D"; cd /; rm -rf "$t"
fi
sudo tee "$D/umpio-runsc-docker" >/dev/null <<EOF
#!/bin/sh
exec $D/runsc --ignore-cgroups --allow-suid --overlay2=none --dcache=100000 --net-raw --allow-packet-socket-write "\$@"
EOF
sudo chmod 755 "$D/umpio-runsc-docker"
"$D/runsc" --version | head -1
ls -l "$D"
