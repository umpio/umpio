#!/bin/sh
# In a golang container in umpio's VM: runsc from gVisor's go branch with PR #15751's overlay
# change applied, written to /out/runsc.
set -eu
apk add -q git curl
git clone -q --depth 1 -b go https://github.com/google/gvisor /src
cd /src
echo "go branch at $(git log -1 --format='%h %cs %s' | cut -c1-80)"
curl -fsSL https://github.com/google/gvisor/pull/15751.diff -o /tmp/pr.diff
git apply --include=pkg/sentry/fsimpl/overlay/filesystem.go /tmp/pr.diff
git diff --stat
CGO_ENABLED=0 go build -trimpath -o /out/runsc ./runsc
CGO_ENABLED=0 go build -trimpath -o /out/gvisor_sentry ./runsc/cmd/sentry
/out/runsc --version | head -1
