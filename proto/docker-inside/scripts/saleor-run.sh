#!/bin/bash
# In the saleor env: the dev container's sidecars as inner containers, the env as the `saleor`
# service (its Dockerfile's packages, uv sync), service names in /etc/hosts, then migrate and a
# slice of the tests against postgres and valkey.
cd /workspace || exit 1
C="docker compose -f .devcontainer/docker-compose.yml"
t0=$(date +%s)
for p in libffi8 libgdk-pixbuf-2.0-0 liblcms2-2 libopenjp2-7 libssl3t64 libtiff6 libwebp7 libpq5 \
  shared-mime-info libmagic1 media-types; do
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $p >/dev/null 2>&1 || echo "no package $p"
done
$C up -d db cache mailpit dashboard 2>&1 | tail -2
for s in db cache mailpit dashboard; do
  ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$($C ps -q $s)")
  grep -q " $s\$" /etc/hosts || echo "$ip $s" | sudo tee -a /etc/hosts >/dev/null
done
echo "sidecars up after $(( $(date +%s) - t0 ))s"
set -a; . .devcontainer/common.env; . .devcontainer/backend.env; set +a
uv sync --locked > /tmp/uv.log 2>&1 || { echo "uv sync failed"; tail -5 /tmp/uv.log; exit 1; }
echo "uv sync done after $(( $(date +%s) - t0 ))s"
uv run python manage.py migrate > /tmp/migrate.log 2>&1 && echo "migrate ok" || { echo "migrate failed"; tail -5 /tmp/migrate.log; }
uv run pytest saleor/core/tests -q -p no:cacheprovider > /tmp/pytest.log 2>&1; echo "pytest exit=$?"
tail -3 /tmp/pytest.log
curl -fsS -o /dev/null -w "dashboard http %{http_code}\n" http://dashboard/ || true
echo "total $(( $(date +%s) - t0 ))s"
