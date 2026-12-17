#!/bin/bash
# Spike 2, run in umpio's VM. A tun link between a dev container (gVisor, or plain crun) with no
# network and a peer (crun) standing in for the gate: tunpump attaches each tun and joins them
# over a SOCK_SEQPACKET unix socket on a shared volume; iproute2 configures the dev end over
# netlink. Then iperf3 over the link, against the same pair on an internal podman bridge.
set -u
IMG=localhost/umpio-dev-spike-net:3
W=/usr/local/lib/gvisor
P=umpio-dev-spike
GV=(--runtime "$W/umpio-runsc-spike-open" --security-opt label=disable)
CR=(--device /dev/net/tun --security-opt label=disable)

sudo tee "$W/umpio-runsc-spike-open" >/dev/null <<EOF
#!/bin/sh
exec $W/runsc --ignore-cgroups --allow-suid --overlay2=none --dcache=100000 --host-uds=open "\$@"
EOF
sudo chmod 755 "$W/umpio-runsc-spike-open"

cleanup() {
  podman rm -f $P-peer $P-dev >/dev/null 2>&1
  podman volume rm -f $P-link >/dev/null 2>&1
}

iperf() { # $1: server address, from the dev container: upload, then download (-R)
  for dir in "dev->peer:" "peer->dev:-R"; do
    podman exec $P-dev iperf3 -c "$1" -t 8 ${dir#*:} 2>&1 | grep -E "receiver|error" |
      sed "s/^/  ${dir%%:*} /"
  done
}

tun_case() { # $1: label; rest: runtime options for the dev container
  local label=$1; shift
  cleanup
  podman volume create $P-link >/dev/null
  podman run -d --name $P-peer --network none --cap-drop all --cap-add NET_ADMIN "${CR[@]}" \
    -v $P-link:/link $IMG sh -c \
    'iperf3 -s -D; tunpump listen /link/l.sock 2>/tmp/pump.log & sleep 0.5
     ip addr add 169.254.1.1 peer 169.254.1.2 dev tun0; ip link set tun0 mtu 1400 up; sleep 600' >/dev/null
  sleep 1
  podman run -d --name $P-dev --network none --cap-drop all --cap-add NET_ADMIN "$@" \
    -v $P-link:/link $IMG sh -c \
    'tunpump connect /link/l.sock 2>/tmp/pump.log & sleep 0.5
     { ip link set tun0 mtu 1400 up; ip addr add 169.254.1.2 peer 169.254.1.1 dev tun0
       ip route add default dev tun0; } >/tmp/ip.log 2>&1; sleep 600' >/dev/null
  sleep 3
  echo "=== tun link, dev on $label"
  podman exec $P-dev sh -c 'cat /tmp/pump.log /tmp/ip.log; ip -br addr; ip route' 2>&1 | sed 's/^/  /'
  podman exec $P-peer cat /tmp/pump.log 2>&1 | sed 's/^/  peer: /'
  iperf 169.254.1.1
}

bridge_case() { # $1: label; rest: runtime options for the dev container
  local label=$1; shift
  cleanup
  podman network create --internal $P-br >/dev/null 2>&1
  podman run -d --name $P-peer --network $P-br $IMG iperf3 -s >/dev/null
  local ip
  ip=$(podman inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' $P-peer)
  podman run -d --name $P-dev --network $P-br "$@" $IMG sleep 600 >/dev/null
  sleep 2
  echo "=== bridge, dev on $label"
  iperf "$ip"
}

tun_case "gVisor" "${GV[@]}"
tun_case "crun" "${CR[@]}"
bridge_case "gVisor" "${GV[@]}"
bridge_case "crun"
cleanup
podman network rm -f $P-br >/dev/null 2>&1
