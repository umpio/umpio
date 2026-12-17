#!/bin/sh
# In the env: replace Debian's Docker 26 daemon with Docker's static 29 build.
set -e
cd /tmp
curl -fsSLo docker.tgz https://download.docker.com/linux/static/stable/aarch64/docker-29.10.2.tgz
rm -rf docker && tar xzf docker.tgz
sudo pkill dockerd || true
sleep 2
sudo pkill containerd || true
sleep 1
# runc stays Debian's, behind the CA wrapper in /usr/local/sbin.
for b in containerd containerd-shim-runc-v2 ctr docker docker-init docker-proxy dockerd; do
  sudo install -m 755 docker/$b /usr/local/bin/$b
done
sudo sh -c "nohup /usr/local/bin/dockerd --iptables=false --ip6tables=false > /tmp/dockerd.log 2>&1 &"
for i in $(seq 1 30); do sudo docker info >/dev/null 2>&1 && break; sleep 1; done
sudo docker version --format '{{.Server.Version}}'
sudo iptables-legacy -t nat -C POSTROUTING -s 172.17.0.0/16 ! -o docker0 -j MASQUERADE 2>/dev/null \
  || sudo iptables-legacy -t nat -A POSTROUTING -s 172.17.0.0/16 ! -o docker0 -j MASQUERADE
