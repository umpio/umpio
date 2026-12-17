# Docker inside an env: prototype

Not for merging. This folder holds the design and the evidence behind it, until the feature
lands and the design moves to `docs/design/`.

- `design.md` is the design, with the results of each experiment. Each claim is marked as
  measured [M], read in the code [V], found on the web [W], or inferred [I].
- `kata.md` is the side study of Kata Containers in place of gVisor.
- `scripts/` holds what ran the experiments. `u` is the prototype's umpio: a debug build with
  `UMPIO_PROTO_DOCKER=1` and a config home per runtime (`RT=podman`, `apple` or `sysbox`)
  beside it. Copy `config.toml` into a home first. `mkenv.sh` makes an env from a folder
  (`project/` is the compose pair the basic tests use) and starts Docker in it. Scripts named
  for the VM run there through `podman machine ssh umpio bash -s < script`.
- `results/` holds the output of the runs that the design's tables report.

The code is in `cli/src/env.rs` behind `UMPIO_PROTO_DOCKER`, plus two overrides:
`UMPIO_PROTO_RUNSC` (the runsc wrapper for Docker envs) and `UMPIO_PROTO_GVISOR_STORE=volume`
(Docker's store on the env's volume under gVisor in place of the tmpfs).
