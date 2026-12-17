#!/bin/sh
# In an ubuntu:22.04 container in umpio's VM (gVisor's own builder base): the release tarball
# of gVisor release-20261214.0 with PR #15751 applied, built by Bazel, to /out/gvisor.tar.bz2.
# /cache is a volume, so a retry keeps what Bazel fetched and built.
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq curl git python-is-python3 python3 build-essential zip unzip \
  pkg-config patch clang libssl-dev libffi-dev >/dev/null
if [ ! -x /cache/bazel ]; then
  curl -fsSL https://releases.bazel.build/9.3.3/release/bazel-9.3.3-linux-arm64 -o /cache/bazel
  chmod 755 /cache/bazel
fi
id b >/dev/null 2>&1 || useradd -m b
rm -rf /cache/src
git clone -q --depth 1 -b release-20261214.0 https://github.com/google/gvisor /cache/src
cd /cache/src
curl -fsSL https://github.com/google/gvisor/pull/15751.diff -o /tmp/pr.diff
if git apply /tmp/pr.diff; then
  echo "built from: release-20261214.0 + PR #15751"
else
  echo "the diff didn't apply to the tag: building the PR's head instead"
  git fetch -q --depth 1 origin pull/15751/head && git checkout -q FETCH_HEAD
  echo "built from: PR #15751 head $(git log -1 --format='%h %cs')"
fi
git diff --stat HEAD
chown -R b /cache /out
su b -c "cd /cache/src && /cache/bazel --output_user_root=/cache/bazel-root build --jobs=6 \
  //debian:gvisor-release-tar-bz2" 2>&1 | grep -v -E '^(INFO|Loading|Analyzing|\[)' | tail -25
f=$(su b -c "cd /cache/src && /cache/bazel --output_user_root=/cache/bazel-root cquery \
  --output=files //debian:gvisor-release-tar-bz2 2>/dev/null" | head -1)
cp -L "/cache/src/$f" /out/gvisor.tar.bz2
ls -l /out/gvisor.tar.bz2
