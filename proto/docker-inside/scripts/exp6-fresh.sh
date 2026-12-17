#!/bin/sh
# Experiment 6, inside the env: Docker 29 on a fresh data root on the volume (containerd's
# image store, as a new install gets), the same checks, and a large pull.
say() { printf '%-34s %s\n' "$1" "$2"; }
D="sudo docker"
sudo pkill dockerd; sleep 3; sudo pkill containerd; sleep 1
sudo find /run/docker /run/containerd -name '*.pid' -delete 2>/dev/null; sudo rm -f /run/docker.pid
sudo sh -c "nohup /usr/local/bin/dockerd --data-root /var/lib/docker/fresh29 --iptables=false --ip6tables=false > /tmp/dockerd29.log 2>&1 &"
for i in $(seq 1 60); do $D info >/dev/null 2>&1 && break; sleep 1; done
sudo chmod 666 /var/run/docker.sock
$D info --format 'driver={{.Driver}} {{range .DriverStatus}}{{index . 0}}={{index . 1}} {{end}}'
out=$($D run --rm debian:trixie-slim sh -c 'apt-get update -qq >/dev/null 2>&1 &&
  apt-get install --reinstall -y -qq libc6 libcap2 >/dev/null 2>&1 && echo REINSTALL-OK' 2>&1)
say "reinstall libc6, libcap2" "$(echo "$out" | tail -1 | cut -c1-100)"
if $D build -q -t proto-70 /tmp/l >/tmp/l29.log 2>&1; then
  say "70 layers" "$($D run --rm proto-70 sh -c 'cat /f1 /f69 | tr "\n" " "')"
else say "70 layers" "FAILED: $(tail -1 /tmp/l29.log | cut -c1-100)"; fi
echo "MARK before-pull"; sleep 4
s=$(date +%s)
$D pull -q mysql:8.4 >/dev/null 2>&1 && $D pull -q postgres:17 >/dev/null 2>&1
say "pull mysql:8.4, postgres:17" "$(( $(date +%s) - s ))s"
echo "MARK after-pull"; sleep 4
say "mysql runs" "$($D run --rm --entrypoint mysqld mysql:8.4 --version 2>&1 | cut -c1-60)"
$D system df | head -2
sudo du -sh /var/lib/docker/fresh29
