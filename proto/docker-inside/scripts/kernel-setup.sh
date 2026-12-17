#!/bin/sh
# In an Apple env: Debian's Docker with its own iptables (a real kernel), /proc/sys writable for
# the sysctls dockerd sets on inner containers.
set -e
sudo apt-get update -qq >/dev/null
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq docker.io docker-compose jq >/dev/null
sudo mount -o remount,rw /proc/sys 2>/dev/null || echo no-remount
sudo sh -c "nohup dockerd > /tmp/dockerd.log 2>&1 &"
for i in $(seq 1 30); do sudo docker info >/dev/null 2>&1 && break; sleep 1; done
sudo docker version --format '{{.Server.Version}}'
sudo docker info --format '{{.Driver}} cgroup v{{.CgroupVersion}} {{.KernelVersion}}'
ip -o link | awk '{print $2, $4, $5}'
