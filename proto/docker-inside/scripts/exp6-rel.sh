#!/bin/sh
# On the Mac: experiment 6 on a stock gVisor release (R, default 20261229.0) installed beside
# umpio's: dockn with Docker 29's store on its volume, the in-env checks, both triggers of
# #15751, then a stop and `up` with the store kept.
set -u
P=$(cd "$(dirname "$0")" && pwd)
R=${R:-20261229.0}
export UMPIO_PROTO_RUNSC=/usr/local/lib/gvisor-$R/umpio-runsc-docker
export UMPIO_PROTO_GVISOR_STORE=volume
cd "$P" || exit 1
alive() { podman inspect umpio-dev-dockn --format 'dev container: {{.State.Status}}'; }

echo "=== gVisor $R beside umpio's"
podman machine ssh umpio "R=$R bash -s" < gvisor-rel.sh 2>&1 | head -1

echo "=== dockn"
if [ -f "$P/home-podman/config/envs/dockn.toml" ]; then
  # A run that stopped after mkenv's init: its allows are in; the rest of mkenv.
  ./u up -e dockn < /dev/null 2>&1 | tail -3
  ./u shell -e dockn -- sh -c "sudo tee /usr/local/sbin/runc >/dev/null && sudo chmod 755 /usr/local/sbin/runc" < runc-ca.sh
  ./u shell -e dockn -- sh -s < docker-setup.sh 2>&1 | tail -2
else
  RT=podman ./mkenv.sh dockn "$P/project" || exit 1
fi
for h in download.docker.com dl-cdn.alpinelinux.org deb.debian.org; do
  ./u allow "$h" -e dockn < /dev/null 2>&1 | tail -1
done
./u shell -e dockn -- sh -s < docker29.sh 2>&1 | tail -2
./u shell -e dockn -- sh -c "cat > /tmp/gate-tests.sh" < gate-tests.sh
echo "runsc of the env's sandboxes:"
podman machine ssh umpio "for p in \$(pgrep -f runsc-sandbox); do sudo readlink /proc/\$p/exe; done | sort | uniq -c"

echo "=== in the env"
./u shell -e dockn -- sh -s < exp6-in.sh 2>&1

for m in upper lower; do
  echo "=== #15751, $m"
  ./u shell -e dockn -- sh -c "cat > /tmp/t15751.sh" < exp6-15751.sh
  timeout 90 ./u shell -e dockn -- sh /tmp/t15751.sh "$m" < /dev/null 2>&1 | tail -3
  alive
done

echo "=== stop, then up: the store kept"
./u down -e dockn < /dev/null 2>&1 | tail -1
./u up -e dockn < /dev/null 2>&1 | tail -1
./u shell -e dockn -- sh -s < exp6-again.sh 2>&1
alive
