#!/bin/bash
# Spike 1, run in umpio's VM: a gVisor container with no network creates tun0 and runs the dev
# end of the tun link, with each host-uds setting; a plain container then tries to connect.
set -u
W=/usr/local/lib/gvisor
for uds in none create; do
  wrap=$W/umpio-runsc-spike-$uds
  sudo tee "$wrap" >/dev/null <<EOF
#!/bin/sh
exec $W/runsc --ignore-cgroups --allow-suid --overlay2=none --dcache=100000 --host-uds=$uds "\$@"
EOF
  sudo chmod 755 "$wrap"
  podman volume rm -f umpio-dev-spike-link >/dev/null 2>&1
  podman volume create umpio-dev-spike-link >/dev/null
  echo "=== host-uds=$uds"
  podman run -d --name umpio-dev-spike-dev --runtime "$wrap" --security-opt label=disable --network none \
    --cap-drop all --cap-add NET_ADMIN -v umpio-dev-spike-link:/link \
    localhost/umpio-tools:proto sh -c \
    '/dist/bin/sandbox net --socket /link/net.sock >/tmp/net.log 2>&1 & sleep 1; chmod 666 /link/net.sock; sleep 600' >/dev/null
  sleep 3
  podman exec umpio-dev-spike-dev sh -c 'cat /tmp/net.log; echo "-- dev"; cat /proc/net/dev | tail -n +3; echo "-- route"; cat /proc/net/route; ls -l /link'
  echo "-- socket on the volume, seen from the VM"
  sudo ls -l "$(podman volume inspect -f '{{.Mountpoint}}' umpio-dev-spike-link)"
  echo "-- connect from a plain container (crun)"
  podman run --rm --network none -v umpio-dev-spike-link:/link localhost/umpio-dev-spike-socat:1 \
    sh -c "timeout 2 socat -u UNIX-CONNECT:/link/net.sock - </dev/null; echo socat exit \$?" 2>&1 | tail -3
  podman rm -f umpio-dev-spike-dev >/dev/null
done
podman volume rm -f umpio-dev-spike-link >/dev/null
