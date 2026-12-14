# Changing an env

A running env keeps its workspace and home when you change it, and most changes are a single
command that it applies at once ([every command](../commands.md)). Each command writes the env's
file and ends by printing what it set and the command that changes it again. `umpio status`
shows what the env has now.

| taken at once                                                      | needs `umpio up --recreate` (volumes kept)     |
| ------------------------------------------------------------------ | ---------------------------------------------- |
| rules and requests, credentials, variables, shares, servers, repos | another image, isolation, sudo, memory or CPUs |

`umpio up` says when a recreate is due, such as after an umpio update.

A rule works the next time the fetch is tried, and `--for` makes it expire by itself:

![A fetch the gate denies, umpio allow with --for 1h, and the same fetch answered](../casts/allow.gif)

## Repositories

`umpio repo add acme/api` adds a repo to your env alone. To add it for the team, put it in the
launchpad's `umpio.toml` (`[repos.api] url = "…"`) and commit it. Each developer's env reads a
separate copy of the launchpad in `/workspace`, which picks up the change in one of two ways:

- If the launchpad is in git, run `git pull` in `/workspace`, then `umpio up`.
- If the launchpad is a folder on this machine, `umpio up` offers its changed `umpio.toml`, and
  `umpio project apply --from-folder` takes it without asking.

`up` shows what changed, applies it once you say yes, and then clones the new repo
([several repositories](multi-repo.md)).

## Toolchains

Toolchains come from the project's version files (`.nvmrc`, `mise.toml`, …), so to change a
toolchain, edit its file in the env and open a new shell. `umpio init` on a running env reads
the files again and offers the presets they suggest.
