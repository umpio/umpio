# Docker inside an env

An env can run a Docker daemon of its own, so compose, Testcontainers and `docker build` work
there as on a laptop. Its containers stay inside the env: they reach only what the env may,
through the gate, and a bind mount names a folder of the env, never one of this machine.

```console
$ umpio docker on -e web
$ umpio up -e web --recreate
```

`umpio init --docker` makes a new env with it. The daemon starts at the first `docker` command
in the env, so an env that never uses Docker runs none. `umpio docker off -e web` turns it off
again, and a dev container made the other way takes the change at `umpio up --recreate`.

A project whose code needs Docker says so in its `umpio.toml`, and `up` asks each developer,
with "Not now" first:

```toml
[needs]
docker = true
```

## Where it runs

| runtime                                            | Docker inside                                                           |
| -------------------------------------------------- | ----------------------------------------------------------------------- |
| podman on gVisor (umpio's VM, or Linux with runsc) | from gVisor release 20261229.0, which `umpio setup` installs            |
| podman with `isolation = "container"`              | yes                                                                     |
| Apple's `container`                                | yes                                                                     |
| Docker under Sysbox                                | yes                                                                     |
| Docker without Sysbox                              | no, and it stops running envs in 0.10 ([below](#docker-without-sysbox)) |

An env with `sudo = false` can't have Docker, because the daemon's socket is root in the env.
An organization's baseline can take it away with `docker = false`.

## Images

Pulls go through the gate like any other request. `umpio docker on` adds the `docker-hub`
preset, which reads from Docker Hub, and the `ghcr` preset reads from GitHub's registry: add it
to the env's `presets` with `umpio edit`, or approve the sandbox's request for it. A registry
keeps image layers on storage hosts it redirects to, and the gate lets each redirect through
only for the URL the registry named, for ten minutes.

For a private registry, `docker login` inside the env works under an allow rule for its host.
The login is then a secret inside the env, in `~/.docker/config.json`.

umpio runs images for the env's own architecture only: an image built only for amd64 doesn't
run on an Apple silicon Mac, on any runtime. Its container doesn't start, and Docker's error
names the image's platform and the env's.

## HTTPS in containers

Every container gets the env's CA bundle and the variables that tools read it from
(`SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`, `REQUESTS_CA_BUNDLE` and others), so HTTPS through the
gate verifies. A running container's system store, and a bundle file its image names in one of
those variables itself, also hold the env's CA, after the image's own.

A build step gets only the variables, so that nothing of umpio's lands in the image. A tool
there that reads only the system store, such as apt from an `https` source, can't verify the
gate. An uninspected tunnel to its host lets it check the real certificate:

```console
$ umpio allow -e web deb.debian.org --port 443 --tunnel
```

Java reads its own trust store, which umpio doesn't change in a container.

## Ports and names

Docker publishes a port in the env, so it is on `localhost` there, and from 1024 up on
`localhost` on this machine, as any port the env listens on. Testcontainers reaches its
containers on `localhost`, because umpio sets `TESTCONTAINERS_HOST_OVERRIDE`. Containers reach
each other by their compose service names, and the env reaches them on their published ports.

## Storage

Images, containers, volumes and the build cache are in the env's `docker` volume. They survive
a stop and `umpio up --recreate`, and `umpio rm` removes them with the env. `umpio export`
leaves them out, so images come back from their registries after an import. `umpio prune`
never removes a volume, so `docker system prune` inside the env gives the space back.

## Docker without Sysbox

Without Sysbox, Docker gives a container no user namespace of its own, so a daemon inside an
env would need a privileged container, which is root in Docker's VM. umpio stops running envs
on such a Docker in 0.10, and `umpio setup` offers it only to a machine already on it. To move
to podman (or `container` on macOS 26), export each env before you set up the new runtime,
which can't read the old one's volumes ([to another runtime](moving-envs.md#to-another-runtime)).

## What changes in a Docker env

The dev container holds every capability, inside its isolation: gVisor's kernel, Apple's VM, or
the env's own user namespace. On gVisor it can also open raw and packet sockets. None of it
reaches past the gate ([SECURITY.md](../../SECURITY.md#isolation)).
