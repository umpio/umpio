#!/bin/sh
# Prototype: runc for dockerd and BuildKit inside an umpio env. Every container it creates gets
# the env's CA bundle (public roots plus the gate's CA), so HTTPS through the gate verifies.
REAL=/usr/bin/runc
BUNDLE_PEM=/etc/umpio/ca-bundle.pem
bundle=""
prev=""
create=""
for a in "$@"; do
  case "$prev" in --bundle|-b) bundle="$a" ;; esac
  case "$a" in
    --bundle=*) bundle="${a#--bundle=}" ;;
    create|run) create=1 ;;
  esac
  prev="$a"
done
if [ -n "$create" ] && [ -z "$bundle" ]; then bundle="$PWD"; fi
spec="$bundle/config.json"
if [ -n "$create" ] && [ -f "$spec" ] && [ -f "$BUNDLE_PEM" ]; then
  jq --arg pem "$BUNDLE_PEM" '
    .mounts += [
      {destination: $pem, type: "bind", source: $pem, options: ["rbind", "ro", "nosuid", "nodev"]},
      {destination: "/etc/ssl/certs/ca-certificates.crt", type: "bind", source: $pem,
       options: ["rbind", "ro", "nosuid", "nodev"]}
    ]
    | .process.env += [
      "SSL_CERT_FILE=\($pem)", "NODE_EXTRA_CA_CERTS=\($pem)", "REQUESTS_CA_BUNDLE=\($pem)",
      "CURL_CA_BUNDLE=\($pem)", "PIP_CERT=\($pem)", "CARGO_HTTP_CAINFO=\($pem)",
      "GIT_SSL_CAINFO=\($pem)", "DENO_CERT=\($pem)", "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH=\($pem)"
    ]' "$spec" > "$spec.umpio" && mv "$spec.umpio" "$spec"
fi
exec "$REAL" "$@"
