# Install details

The [README](../README.md) is the overview, and the [guides](guides/README.md) go step by step.

| platform                                     | install                                                                                            |
| -------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| macOS, Linux                                 | `curl -fsSL https://raw.githubusercontent.com/umpio/umpio/main/install.sh \| sh`                   |
| macOS, Linux (Homebrew)                      | `brew install umpio/tap/umpio`                                                                     |
| Linux, no script                             | a `.tar.gz` from [Releases](https://github.com/umpio/umpio/releases), checked against `SHA256SUMS` |
| from source                                  | `just link-dev`, then `umpio-dev setup --build` ([a source build](#a-source-build))                |
| Windows (Scoop; not yet verified end to end) | `scoop bucket add umpio https://github.com/umpio/scoop-umpio` then `scoop install umpio`           |

Then run `umpio setup` once.

The script installs into `~/.local/bin` without root. It checks the download against the
release's checksums and, when the GitHub CLI is logged in, against its build provenance. Every
release carries both, and `gh attestation verify <file> --repo umpio/umpio` checks a download
by hand. [SECURITY.md](../SECURITY.md#what-umpio-contacts) covers what umpio itself downloads
and how its images are signed.

## Runtimes

umpio runs envs on a container runtime you have installed, and `umpio setup` doesn't install
one.

| runtime                                                                                                          | oldest |
| ---------------------------------------------------------------------------------------------------------------- | ------ |
| Apple's [`container`](https://github.com/apple/container/releases)                                               | 1.7.1  |
| [podman](https://podman.io/docs/installation)                                                                    | 5.2    |
| [Docker](https://docs.docker.com/engine/install/) with [Sysbox](https://github.com/nestybox/sysbox#installation) | 28     |

Apple's `container` needs macOS 26 or later on Apple silicon. When several runtimes are
installed, setup asks which one to use. `umpio setup --runtime podman` (or `container`,
`docker`) chooses without asking, and `--yes` or a run without a terminal keeps the current
runtime or takes the first. [Platforms](how-it-works.md#platforms) covers how they differ.
Setup offers Docker without Sysbox only to a machine already on it, and envs run there until
0.10 ([Docker without Sysbox](guides/docker.md#docker-without-sysbox)).

## Upgrade

`umpio upgrade` updates a script or tarball install, while Homebrew (`brew upgrade umpio`) and
Scoop (`scoop update umpio`) update the installs they made. The next `umpio up` moves each env's
gate and the vault onto the new release, and `umpio up --recreate` moves the env's dev container
too, keeping its volumes. [CHANGELOG.md](../CHANGELOG.md) lists what changed.

## Uninstall

`umpio uninstall` lists what it removes and asks once. It removes every env, the vault, the
images, the keychain entries, and umpio's config and data. The binary stays, and you remove it
with `brew uninstall umpio`, with `scoop uninstall umpio`, or by deleting `~/.local/bin/umpio`.

## A source build

A source build runs as `umpio-dev`, a separate install beside a release in the same VM, with its
own config, envs, vault and keychain entries. It never touches the release's envs
([CLAUDE.md](../CLAUDE.md#working-on-this-repo)). `just link-dev` links `umpio-dev` to the
checkout's debug build, and
[Moving envs](guides/moving-envs.md#from-a-source-build-to-the-release) covers taking an env
from it to the release.

## Tab completion

Completion covers commands, flags, env names, agents, editors, presets, and folders and files
where a command takes one. Homebrew installs it. Otherwise, add one line to the shell's startup
file:

| shell      | line                                                                                                | file                                    |
| ---------- | --------------------------------------------------------------------------------------------------- | --------------------------------------- |
| fish       | `COMPLETE=fish umpio \| source`                                                                     | `~/.config/fish/completions/umpio.fish` |
| zsh        | `source <(COMPLETE=zsh umpio)`                                                                      | `~/.zshrc`                              |
| bash       | `source <(COMPLETE=bash umpio)`                                                                     | `~/.bashrc`                             |
| PowerShell | `$env:COMPLETE = "powershell"; umpio \| Out-String \| Invoke-Expression; Remove-Item Env:\COMPLETE` | `$PROFILE`                              |
