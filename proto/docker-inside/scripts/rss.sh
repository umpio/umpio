#!/bin/bash
# In umpio's VM: the resident memory of a gVisor sandbox's sentry, every 2 s, for $2 seconds.
# $1: the container's ID.
pid=""
for p in $(pgrep -f "runsc.*boot.*$1"); do
  grep -q 'gvisor_sentry' /proc/$p/status 2>/dev/null && pid=$p
done
[ -z "$pid" ] && { echo "no sentry found"; exit 1; }
end=$(( $(date +%s) + $2 ))
while [ "$(date +%s)" -lt "$end" ]; do
  echo "$(date +%T) $(awk '/VmRSS/{printf "%d MB", $2/1024}' /proc/$pid/status)"; sleep 2
done
