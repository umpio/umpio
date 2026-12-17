#!/bin/sh
# Experiment 6, on the Mac: a gVisor env (runsc release-20261214.0) whose Docker 29 keeps its
# store on the env's `docker` volume, overlay on the gofer-backed mount.
set -u
P=$(cd "$(dirname "$0")" && pwd)
export UMPIO_PROTO_RUNSC=/usr/local/lib/gvisor-20261214.0/umpio-runsc-docker
export UMPIO_PROTO_GVISOR_STORE=volume
cd "$P" || exit 1
RT=podman ./mkenv.sh dockn "${PROJECT:-$P/project}" || exit 1
./u allow download.docker.com -e dockn < /dev/null | tail -1
./u shell -e dockn -- sh -s < docker29.sh 2>&1 | tail -2
