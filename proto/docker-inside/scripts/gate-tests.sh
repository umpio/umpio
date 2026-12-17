#!/bin/sh
# Inside an env with dockerd running: the project's compose, a published port, HTTPS from an
# inner container, and a build step that fetches over HTTPS. All through the env's gate.
cd /workspace || exit 1
D="sudo docker"
say() { printf '%-40s %s\n' "$1" "$2"; }

if $D compose up --abort-on-container-exit --exit-code-from app 2>&1 | grep -q PONG; then
  say "compose (redis pair)" ok
else
  say "compose (redis pair)" FAILED
fi
$D compose down >/dev/null 2>&1

$D run -d --rm --name web -p 18080:80 nginx:alpine >/dev/null 2>&1; sleep 2
if wget -T 5 -qO- http://127.0.0.1:18080 2>/dev/null | grep -q nginx; then
  say "published port" ok
else
  say "published port" FAILED
fi
$D rm -f web >/dev/null 2>&1

out=$($D run --rm curlimages/curl -fsS https://dl-cdn.alpinelinux.org/alpine/ 2>&1)
case "$out" in
  *"<html"*|*"<HTML"*|*"Index of"*) say "inner container, HTTPS" ok ;;
  *) say "inner container, HTTPS" "FAILED: $(echo "$out" | tail -1 | cut -c1-80)" ;;
esac

mkdir -p /tmp/b && printf 'FROM curlimages/curl\nRUN curl -fsS https://dl-cdn.alpinelinux.org/alpine/ > /tmp/x && echo fetched-over-https\n' > /tmp/b/Dockerfile
if $D build --no-cache -q -t proto-build /tmp/b >/tmp/build.log 2>&1; then
  say "build step, HTTPS" ok
else
  say "build step, HTTPS" "FAILED: $(grep -iE 'error|curl' /tmp/build.log | tail -1 | cut -c1-80)"
fi
