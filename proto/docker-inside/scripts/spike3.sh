#!/bin/bash
# Spike 3, run in umpio's VM. (a) The dev end connects to the peer's socket on a volume it
# mounts read-only, under gVisor (host-uds=open) and crun. (b) Which SELinux labels let a crun
# container open /dev/net/tun and attach tun0.
set -u
IMG=localhost/umpio-dev-spike-net:3
W=/usr/local/lib/gvisor
P=umpio-dev-spike
cleanup() {
  podman rm -f $P-peer $P-dev >/dev/null 2>&1
  podman volume rm -f $P-link >/dev/null 2>&1
}

ro_case() { # $1: label; rest: runtime options for the dev container
  local label=$1; shift
  cleanup
  podman volume create $P-link >/dev/null
  podman run -d --name $P-peer --network none --cap-drop all --cap-add NET_ADMIN \
    --device /dev/net/tun --security-opt label=disable -v $P-link:/link $IMG sh -c \
    'tunpump listen /link/l.sock 2>/tmp/pump.log & sleep 0.5
     ip addr add 169.254.1.1 peer 169.254.1.2 dev tun0; ip link set tun0 up; sleep 600' >/dev/null
  sleep 1
  podman run -d --name $P-dev --network none --cap-drop all --cap-add NET_ADMIN "$@" \
    -v $P-link:/link:ro $IMG sh -c \
    'tunpump connect /link/l.sock 2>/tmp/pump.log & sleep 0.5
     ip link set tun0 up; ip addr add 169.254.1.2 peer 169.254.1.1 dev tun0; sleep 600' >/dev/null
  sleep 3
  echo "=== read-only link volume, dev on $label"
  podman exec $P-dev sh -c 'cat /tmp/pump.log; touch /link/x 2>&1 | tail -1
    nc -z -w 2 169.254.1.1 1 2>&1; ping -c1 -W2 169.254.1.1 2>&1 | grep -E "bytes from|loss"' |
    sed 's/^/  /'
}

label_case() { # $1: SELinux option, or "default"
  local opt=()
  [ "$1" = default ] || opt=(--security-opt "label=$1")
  echo "=== crun, label $1"
  podman run --rm --network none --cap-drop all --cap-add NET_ADMIN --cap-add NET_RAW \
    --device /dev/net/tun "${opt[@]}" $IMG sh -c \
    'timeout 2 tunpump connect /nonexistent 2>&1 | head -2; cat /proc/self/attr/current; echo' |
    sed 's/^/  /'
}

ro_case "gVisor" --runtime "$W/umpio-runsc-spike-open" --security-opt label=disable
ro_case "crun" --device /dev/net/tun --security-opt label=disable
for l in default type:container_engine_t type:container_init_t; do label_case "$l"; done
cleanup
echo "=== SELinux denials logged"
sudo ausearch -m avc -ts recent 2>/dev/null | grep -o 'avc: .*tun[^ ]*.*' | sort -u | head -5
sudo journalctl -k --since "-5min" 2>/dev/null | grep -i "avc.*tun" | tail -3
