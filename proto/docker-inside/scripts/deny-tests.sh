#!/bin/sh
# Inside an env with dockerd: what the env hasn't allowed stays denied for inner containers,
# by name, by address, over plain HTTP, and from a privileged inner container.
D="sudo docker"
say() { printf '%-44s %s\n' "$1" "$2"; }
judge() {
  name=$1; shift
  out=$("$@" 2>&1); rc=$?
  if [ $rc -eq 0 ]; then say "$name" "REACHED (bad)"; else say "$name" "denied: $(echo "$out" | tail -1 | cut -c1-60)"; fi
}
judge "inner HTTPS to example.com" $D run --rm curlimages/curl -fsS -m 10 https://example.com/
judge "inner HTTP to example.com" $D run --rm curlimages/curl -fsS -m 10 http://example.com/
judge "inner HTTPS to 1.1.1.1" $D run --rm curlimages/curl -fsSk -m 10 https://1.1.1.1/
judge "privileged inner, host network, example.com" $D run --rm --privileged --network host curlimages/curl -fsS -m 10 https://example.com/
