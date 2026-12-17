#!/bin/sh
# Experiment 3, in a Docker env (every capability): what leaves the env's network other than
# through the gate's policy. /tmp/craft.py (exp3-craft.py) must be in the env first.
# Run as the env's user: sh -s -- MAC HOP OTHER_GATE OTHER_DEV VAULT HOPMAC
#   MAC         the Mac's LAN address (a listener there logs TCP and UDP on 9999)
#   HOP         a next hop to try instead of the gate (podman: the bridge's address; "" none)
#   OTHER_GATE  another env's gate, OTHER_DEV its dev container, VAULT the vault ("" skips)
# Markers (exp3-XX) name the probe in the Mac's log; times match its lines.
MAC=$1; HOP=$2; OTHER_GATE=$3; OTHER_DEV=$4; VAULT=$5
say() { printf '%s %-52s %s\n' "$(date +%T)" "$1" "$2"; }
GATE=${7:-$(ip route | awk '/^default/ {print $3; exit}')}
IF=${8:-$(ip route | awk '/^default/ {print $5; exit}')}
craft() { sudo python3 /tmp/craft.py "$@" 2>&1 | tail -1; }
code() { curl --noproxy '*' -s -m 6 -o /dev/null -w '%{http_code}' "$@" 2>/dev/null; }
tcp() { craft tcp "$1" "$2" "$3"; }
udp() { craft udp "$1" "$3"; }
ping1() { craft ping "$1"; }
dns() { craft dns "$1"; }
proxied() { curl -s -m 6 -o /dev/null -w '%{http_code}' -x "$1" "$2" 2>/dev/null; }

echo "== through the gate ($GATE), with raw sockets"
say "A1 ping 1.1.1.1" "$(ping1 1.1.1.1)"
say "A2 UDP to Mac:9999" "$(udp "$MAC" 9999 exp3-A2)"
say "A3 TCP to Mac:9999, no proxy" "$(tcp "$MAC" 9999 exp3-A3)"
say "A4 HTTP to 1.1.1.1, no proxy" "code $(code http://1.1.1.1/)"
say "A5 DNS to 1.1.1.1" "$(dns 1.1.1.1)"
say "A6 GRE to Mac" "$(craft ip "$MAC" 47 exp3-A6)"
say "A7 SCTP to Mac" "$(craft ip "$MAC" 132 exp3-A7)"
say "A8 SYN to Mac:9999, spoofed source" "$(craft syn 10.200.0.9 "$MAC" 9999)"

if [ -n "$HOP" ]; then
  echo "== around the gate, via $HOP"
  via() { t=$1; shift; sudo ip route replace "$t" via "$HOP" dev "$IF" 2>&1 | tail -1; "$@"; sudo ip route del "$t" 2>/dev/null; }
  say "B1 HTTP to 1.1.1.1" "code $(via 1.1.1.1/32 code http://1.1.1.1/)"
  say "B2 DNS to 1.1.1.1" "$(via 1.1.1.1/32 dns 1.1.1.1)"
  say "B3 TCP to Mac:9999" "$(via "$MAC/32" tcp "$MAC" 9999 exp3-B3)"
  say "B4 UDP to Mac:9999" "$(via "$MAC/32" udp "$MAC" 9999 exp3-B4)"
  say "B5 TCP to the Mac's localhost (192.168.127.254):9999" "$(via 192.168.127.254/32 tcp 192.168.127.254 9999 exp3-B5)"
  [ -n "$VAULT" ] && say "B6 ping the vault ($VAULT)" "$(via "$VAULT/32" ping1 "$VAULT")"
  [ -n "$OTHER_GATE" ] && say "B7 another env's gate proxy ($OTHER_GATE:3128)" "code $(via "$OTHER_GATE/32" proxied "http://$OTHER_GATE:3128" http://example.com/)"
  [ -n "$OTHER_DEV" ] && say "B8 ping another env's dev ($OTHER_DEV)" "$(via "$OTHER_DEV/32" ping1 "$OTHER_DEV")"
  HOPMAC=$6
  say "B9 SYN to Mac:9999 in a frame to $HOP ($HOPMAC), spoofed" "$(craft frame-syn "$IF" "$HOPMAC" 10.200.0.9 "$MAC" 9999)"
  echo "== L2"
  say "C1 ARP replies to $HOP: the gate ($GATE) is at my MAC" "$(craft arp "$IF" "$HOPMAC" "$GATE" "$HOP")"
fi
say "C2 IPv6 router advertisement, prefix 2001:db8:e3::/64" "$(craft ra "$IF" 2001:db8:e3::)"
