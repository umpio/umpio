#!/bin/sh
# Experiment 6, inside the env: gvisor#15751, a rename between two hard links to one file on an
# overlay whose upper layer is on the gofer-backed volume. $1: upper (both names new) or lower
# (the source comes from the image).
case "$1" in
  upper) inner='touch /a && ln /a /b && perl -e '\''rename("/a","/b") or die "rename: $!\n"; print "rename ok\n"'\''' ;;
  lower) inner='ln /usr/bin/ls /usr/bin/ls2 && perl -e '\''rename("/usr/bin/ls","/usr/bin/ls2") or die "rename: $!\n"; print "rename ok\n"'\''; ls -i /usr/bin/ls /usr/bin/ls2' ;;
esac
echo "$inner" | sudo docker run --rm -i debian:trixie-slim sh -s 2>&1 | tail -3
echo "inner exit=$?"
