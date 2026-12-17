#!/bin/sh
# Experiment 6, inside the env after it started again: start Docker 29, then use what the store
# kept without pulling.
say() { printf '%-34s %s\n' "$1" "$2"; }
D="sudo docker"
if ! $D info >/dev/null 2>&1; then
  sudo find /run/docker /run/containerd -name "*.pid" -delete 2>/dev/null; sudo rm -f /run/docker.pid
  sudo sh -c "nohup /usr/local/bin/dockerd --iptables=false --ip6tables=false > /tmp/dockerd.log 2>&1 &"
  for i in $(seq 1 60); do $D info >/dev/null 2>&1 && break; sleep 1; done
  sudo iptables-legacy -t nat -C POSTROUTING -s 172.17.0.0/16 ! -o docker0 -j MASQUERADE 2>/dev/null \
    || sudo iptables-legacy -t nat -A POSTROUTING -s 172.17.0.0/16 ! -o docker0 -j MASQUERADE
  sudo chmod 666 /var/run/docker.sock
fi
say "dockerd" "$($D version --format '{{.Server.Version}}' 2>&1 | tail -1)"
say "images kept" "$($D images -q | wc -l | tr -d ' ') ($($D images --format '{{.Repository}}' | sort -u | tr '\n' ' '))"
s=$(date +%s)
out=$($D run --rm --pull never proto-70 sh -c 'cat /f1 /f69 | tr "\n" " "' 2>&1)
say "run 70 layers, no pull" "$out($(( $(date +%s) - s ))s)"
out=$($D run --rm --pull never debian:trixie-slim sh -c 'ls /usr/bin | wc -l' 2>&1)
say "run debian, no pull" "$out"
cd /workspace && out=$($D compose up --pull never --abort-on-container-exit --exit-code-from app 2>&1 | grep -c PONG)
say "compose, no pull" "PONG x$out"
$D compose down >/dev/null 2>&1
out=$($D run --rm debian:trixie-slim sh -c 'echo new > /n && cat /n' 2>&1)
say "write in a container" "$out"
say "dockerd errors" "$(grep -ciE 'level=(error|fatal)' /tmp/dockerd.log)"
grep -iE 'level=(error|fatal)' /tmp/dockerd.log | cut -c1-160 | head -3
