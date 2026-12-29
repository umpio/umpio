# Runtime images, built from one Rust build stage:
#   umpio-gate   alpine + iptables (transparent redirects), static gate binary
#   umpio-vault  scratch + static vault binary
#   umpio-tools  alpine (to populate env tool volumes; tune2fs sets an Apple volume to
#                discard): sandbox helper, init.sh, briefing, Mozilla CA bundle for images
#                without a system store
# Build one with: podman build --target gate -t localhost/umpio-gate:dev .

# libghostty-vt, the terminal emulator `sandbox pty` keeps a `umpio ui` session's screen in:
# from its release tarballs, their checksums and Zig's pinned in libghostty.sh, for musl.
FROM docker.io/library/alpine:3.23 AS vt
LABEL umpio.build=cache
RUN apk add --no-cache curl xz
COPY tools/libghostty.sh /libghostty.sh
RUN sh /libghostty.sh /vt "$(uname -m)-linux-musl"

# cargo-chef: the dependencies compile in a layer of their own, keyed by the manifests and the
# lockfile, so a change to the workspace's own code recompiles only its crates. CI keeps that layer
# in GitHub's cache (ci.yaml); locally the runtime's layer cache does the same.
FROM docker.io/library/rust:1-alpine AS chef
# On the build stages (planner and build inherit it): their images are build cache, which
# `umpio prune` tells by this label; a source build's older than its current images go.
LABEL umpio.build=cache
RUN apk add --no-cache musl-dev gcc make perl
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /src

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY shared shared
COPY gate gate
COPY vault vault
COPY tools tools
COPY cli cli
COPY integration integration
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=vt /vt /opt/libghostty-vt
ENV LIBGHOSTTY_VT_DIR=/opt/libghostty-vt
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json -p gate -p vault -p tools
COPY Cargo.toml Cargo.lock ./
COPY shared shared
COPY gate gate
COPY vault vault
COPY tools tools
# The host CLI and the integration tests are workspace members, not part of these images.
COPY cli/Cargo.toml cli/Cargo.toml
COPY integration/Cargo.toml integration/Cargo.toml
RUN mkdir -p cli/src integration/src && echo "fn main() {}" > cli/src/main.rs && touch integration/src/lib.rs
RUN cargo build --release --locked -p gate -p vault -p tools && \
    mkdir -p /out /vault-run/umpio-vault && \
    cp target/release/umpio-gate target/release/umpio-vault target/release/sandbox /out/

FROM docker.io/library/alpine:3.23 AS certs
LABEL umpio.build=cache
RUN apk add --no-cache ca-certificates

FROM docker.io/library/alpine:3.23 AS gate
RUN apk add --no-cache iptables
COPY --from=build /out/umpio-gate /usr/local/bin/umpio-gate
ENV UMPIO_RUN_AS=65534
ENTRYPOINT ["/usr/local/bin/umpio-gate"]
CMD ["run"]

FROM scratch AS vault
COPY --from=build /out/umpio-vault /umpio-vault
# The vault's sockets for gates: its user's, and so is a new volume mounted here.
COPY --from=build --chown=65534:65534 /vault-run /run
USER 65534:65534
ENTRYPOINT ["/umpio-vault"]
CMD ["run"]

# init.sh executable whatever mode the checkout kept: `COPY --chmod` needs BuildKit, which
# Docker without buildx lacks.
FROM docker.io/library/alpine:3.23 AS assets
LABEL umpio.build=cache
COPY tools/assets/init.sh /init.sh
RUN chmod 755 /init.sh

# Docker for envs with `docker = true`, copied into their tools volume: Docker's static engine
# and CLI, compose and buildx, pinned by checksum, and Alpine's iptables with the musl loader and
# libraries it runs with, whatever libc the env's image has. Pulled only for such an env.
FROM docker.io/library/alpine:3.23 AS docker-fetch
LABEL umpio.build=cache
ARG DOCKER=29.10.2 COMPOSE=5.8.1 BUILDX=0.39.1
RUN apk add --no-cache curl iptables iptables-legacy
RUN set -eu; a=$(uname -m); case "$a" in \
      x86_64) b=amd64; \
        d=6813af07af22b513006ef8c5a06ce9de8e19342274fdd300999ebd11ef5501d9; \
        c=cf2713394ca63900da5d00e0be12045634cea93a504e1ab2f2ae24eed7f2d359; \
        x=903090816da68f8bc1a2ff5346dd163a5adacfce4548d003c75df42cd47a9bf4 ;; \
      aarch64) b=arm64; \
        d=99b00c61e432feedd1c723fb95c9d8b639e7d46948d527346764f467611d205f; \
        c=e169103deb35aa6633a78eca0a2a0658275d573dd689a33c839c71badfa00cce; \
        x=05c88e0f9152825e609a1cdb391faf14d5f94d23d071eaecb87bae69d98da8b8 ;; \
      *) echo "no Docker for $a" >&2; exit 1 ;; \
    esac; \
    cd /tmp; \
    curl -fsSLo docker.tgz "https://download.docker.com/linux/static/stable/$a/docker-$DOCKER.tgz"; \
    curl -fsSLo docker-compose "https://github.com/docker/compose/releases/download/v$COMPOSE/docker-compose-linux-$a"; \
    curl -fsSLo docker-buildx "https://github.com/docker/buildx/releases/download/v$BUILDX/buildx-v$BUILDX.linux-$b"; \
    printf '%s  docker.tgz\n%s  docker-compose\n%s  docker-buildx\n' "$d" "$c" "$x" | sha256sum -c -; \
    mkdir -p /dist/bin /dist/cli-plugins /dist/sbin /dist/lib; \
    tar xzf docker.tgz --strip-components=1 -C /dist/bin; \
    install -m 755 docker-compose docker-buildx /dist/cli-plugins/; \
    cp /lib/ld-musl-$a.so.1 /dist/lib/ld-musl.so.1; \
    cp -L /usr/lib/libxtables.so.* /usr/lib/libip4tc.so.* /usr/lib/libip6tc.so.* \
      /usr/lib/libnftnl.so.* /usr/lib/libmnl.so.* /dist/lib/; \
    cp -a /usr/lib/xtables /dist/lib/xtables; \
    cp /usr/sbin/xtables-nft-multi /usr/sbin/xtables-legacy-multi /dist/sbin/; \
    for t in iptables ip6tables; do for s in "" -save -restore; do \
      for m in nft legacy; do \
        n="$t$s"; [ "$m" = legacy ] && n="$t-legacy$s"; \
        printf '#!/bin/sh\nd=$(dirname "$(dirname "$0")")\nXTABLES_LIBDIR=$d/lib/xtables exec "$d/lib/ld-musl.so.1" --library-path "$d/lib" "$d/sbin/xtables-%s-multi" %s "$@"\n' \
          "$m" "$t$s" > "/dist/sbin/$n"; \
      done; done; done; \
    chmod 755 /dist/sbin/*; \
    /dist/sbin/iptables --version; /dist/sbin/iptables-legacy --version; \
    mkdir /dist/legacy /dist/wrap; \
    for t in iptables ip6tables; do for s in "" -save -restore; do \
      ln -s "../sbin/$t-legacy$s" "/dist/legacy/$t$s"; \
    done; done; \
    /dist/legacy/iptables --version | grep -q legacy; \
    ln -s /opt/umpio/bin/sandbox /dist/wrap/runc

FROM docker.io/library/alpine:3.23 AS docker
COPY --from=docker-fetch /dist /dist

FROM docker.io/library/alpine:3.23 AS tools
RUN apk add --no-cache e2fsprogs-extra
COPY --from=build /out/sandbox /dist/bin/sandbox
COPY --from=assets /init.sh /dist/init.sh
COPY tools/assets/AGENTS.md /dist/AGENTS.md
COPY --from=certs /etc/ssl/certs/ca-certificates.crt /dist/ca-bundle.base.pem
