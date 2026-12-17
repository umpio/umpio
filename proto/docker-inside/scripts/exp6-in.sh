#!/bin/sh
# Experiment 6, inside the env, dockerd running: what store Docker chose, the basic tests, the
# triggers of gvisor#15569 (dpkg relinking mmap'd libraries), a 70-layer image, an apt build.
D="sudo docker"
say() { printf '%-34s %s\n' "$1" "$2"; }
t() { s=$(date +%s); "$@"; r=$?; echo "$(( $(date +%s) - s ))s"; return $r; }

echo "--- store"
$D info --format 'driver={{.Driver}} root={{.DockerRootDir}} {{range .DriverStatus}}{{index . 0}}={{index . 1}} {{end}}'
findmnt -no FSTYPE,OPTIONS -T /var/lib/docker | cut -c1-100
uname -r

echo "--- basic tests"
sh /tmp/gate-tests.sh

echo "--- gvisor#15569: dpkg relinks mmap'd libraries"
out=$($D run --rm debian:trixie-slim sh -c 'apt-get update -qq >/dev/null 2>&1 &&
  apt-get install --reinstall -y -qq libc6 libcap2 2>&1 | tail -3 && echo REINSTALL-OK' 2>&1)
case "$out" in *REINSTALL-OK*) say "reinstall libc6, libcap2" ok ;;
  *) say "reinstall libc6, libcap2" "FAILED: $(echo "$out" | tail -2 | tr '\n' ' ' | cut -c1-120)" ;; esac

echo "--- 70 layers"
mkdir -p /tmp/l && { echo 'FROM alpine:3.23'; i=1; while [ $i -le 69 ]; do
  echo "RUN echo $i > /f$i && rm -f /etc/motd.$((i-1)) && touch /etc/motd.$i"; i=$((i+1)); done; } > /tmp/l/Dockerfile
if $D build -q -t proto-70 /tmp/l >/tmp/l.log 2>&1; then
  n=$($D run --rm proto-70 sh -c 'cat /f1 /f35 /f69 | tr "\n" " "; ls /etc/motd.* | wc -l')
  say "build and run 70 layers" "ok ($n)"
  say "layers in image" "$($D image inspect -f '{{len .RootFS.Layers}}' proto-70)"
else
  say "build and run 70 layers" "FAILED: $(tail -2 /tmp/l.log | tr '\n' ' ' | cut -c1-120)"
fi

echo "--- apt in a build step"
mkdir -p /tmp/a && printf 'FROM debian:trixie-slim\nRUN apt-get update -qq && apt-get install -y -qq --reinstall libc6 && apt-get install -y -qq curl && curl --version | head -1\n' > /tmp/a/Dockerfile
if $D build --no-cache -q -t proto-apt /tmp/a >/tmp/a.log 2>&1; then say "apt build" ok
else say "apt build" "FAILED: $(grep -iE 'error|panic|no such' /tmp/a.log | tail -2 | tr '\n' ' ' | cut -c1-120)"; fi

echo "--- disk"
sudo du -sh /var/lib/docker 2>/dev/null
$D system df 2>/dev/null
