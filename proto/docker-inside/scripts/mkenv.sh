#!/bin/sh
# mkenv.sh NAME REMOTE [init flags...]: a prototype env for a remote with Docker Hub and ghcr
# allowed, started, with Docker set up inside. RT picks the home (podman, apple, sysbox).
set -e
P=$(cd "$(dirname "$0")" && pwd)
U="$P/u"
name=$1; remote=$2; shift 2
out=$("$U" init "$remote" --name "$name" --no-up --yes "$@" < /dev/null 2>&1) || { echo "$out"; exit 1; }; echo "$out" | tail -2
envfile="$P/home-${RT:-podman}/config/envs/$name.toml"
cat >> "$envfile" <<'EOF'

[[allow]]
host = "registry-1.docker.io"
access = "read"

[[allow]]
host = "auth.docker.io"
access = "read"

[[allow]]
host = "production.cloudflare.docker.com"
access = "read"

[[allow]]
host = "production.cloudfront.docker.com"
access = "read"

[[allow]]
host = "ghcr.io"
access = "read"

[[allow]]
host = "pkg-containers.githubusercontent.com"
access = "read"
EOF
"$U" up -e "$name" < /dev/null 2>&1 | tail -3
"$U" shell -e "$name" -- sh -c "sudo tee /usr/local/sbin/runc >/dev/null && sudo chmod 755 /usr/local/sbin/runc" < "$P/runc-ca.sh"
"$U" shell -e "$name" -- sh -s < "$P/docker-setup.sh" 2>&1 | tail -2
