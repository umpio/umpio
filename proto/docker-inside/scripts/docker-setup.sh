#!/bin/sh
# In any prototype env (UMPIO_PROTO_DOCKER=1): Debian's Docker, started the way this runtime
# needs, behind the runc wrapper that gives inner containers the env's CA bundle.
# stdin: nothing. The wrapper is written by the caller to /usr/local/sbin/runc first.
set -e
if ! command -v dockerd >/dev/null; then
  sudo apt-get update -qq >/dev/null
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq docker.io docker-compose jq iptables >/dev/null
fi
sudo usermod -aG docker "$(id -un)" 2>/dev/null || true
flags=""
case "$(uname -r)" in
  *gvisor*)
    # gVisor: no nftables, no addrtype match; Docker's resolver needs legacy iptables.
    sudo update-alternatives --set iptables /usr/sbin/iptables-legacy >/dev/null
    sudo update-alternatives --set ip6tables /usr/sbin/ip6tables-legacy >/dev/null
    flags="--iptables=false --ip6tables=false"
    kind=gvisor ;;
  *)
    if ip -o link show tun0 >/dev/null 2>&1; then
      # Apple: dockerd sets sysctls on inner containers that the VM's read-only /proc/sys refuses.
      sudo mount -o remount,rw /proc/sys
      kind=apple
    else
      kind=kernel
    fi ;;
esac
cg=/sys/fs/cgroup
if sudo test -w $cg/cgroup.subtree_control && [ -z "$(cat $cg/cgroup.subtree_control)" ]; then
  # A cgroup that holds processes can't hand controllers down: the env's go to a child first.
  sudo sh -c "mkdir -p $cg/init && xargs -rn1 < $cg/cgroup.procs > $cg/init/cgroup.procs 2>/dev/null; \
    sed -e 's/ / +/g' -e 's/^/+/' < $cg/cgroup.controllers > $cg/cgroup.subtree_control"
fi
if ! sudo docker info >/dev/null 2>&1; then
  sudo sh -c "nohup dockerd $flags > /tmp/dockerd.log 2>&1 &"
  for i in $(seq 1 30); do sudo docker info >/dev/null 2>&1 && break; sleep 1; done
fi
if [ "$kind" = gvisor ]; then
  for net in 172.16.0.0/12 192.168.0.0/16; do
    sudo iptables-legacy -t nat -C POSTROUTING -s $net ! -d $net -j MASQUERADE 2>/dev/null \
      || sudo iptables-legacy -t nat -A POSTROUTING -s $net ! -d $net -j MASQUERADE
  done
fi
sudo chmod 666 /var/run/docker.sock
echo "dockerd $(sudo docker version --format '{{.Server.Version}}') on $kind"
