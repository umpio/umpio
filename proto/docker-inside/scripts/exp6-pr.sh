#!/bin/sh
# On the Mac: experiment 6 again on the gVisor build with PR #15751: the env starts, its store is
# kept, both triggers of #15751, then #15569's trigger and 70 layers.
set -u
P=$(cd "$(dirname "$0")" && pwd)
export UMPIO_PROTO_RUNSC=/usr/local/lib/gvisor-20261214.0/umpio-runsc-docker
export UMPIO_PROTO_GVISOR_STORE=volume
cd "$P" || exit 1
podman machine ssh umpio bash -s < install-pr.sh || exit 1
./u up -e dockn < /dev/null 2>&1 | tail -1
./u shell -e dockn -- sh -s < exp6-again.sh 2>&1 | grep -E "dockerd |images kept|no pull"
./u shell -e dockn -- sh -c "cat > /tmp/t15751.sh" < exp6-15751.sh
for m in upper lower; do
  echo "--- #15751, $m"
  timeout 90 ./u shell -e dockn -- sh /tmp/t15751.sh $m < /dev/null 2>&1 | tail -3
  podman inspect umpio-dev-dockn --format 'dev container: {{.State.Status}}'
done
podman machine ssh umpio "sudo grep -m1 '^panic' /tmp/runsc-panic-dockn.log 2>/dev/null | cut -c1-160"
echo "--- the rest of experiment 6"
./u shell -e dockn -- sh -c "cat > /tmp/gate-tests.sh" < gate-tests.sh
./u shell -e dockn -- sh -s < exp6-in.sh 2>&1 | grep -E "^---|driver=|ok|FAILED|layers"
