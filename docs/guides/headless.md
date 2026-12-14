# Headless runs

`umpio run` gives an agent one prompt with no one at the terminal and its permission prompts
off, then prints its answer on stdout. Progress goes to stderr, followed at the end by what the
gate denied, and the exit code is the agent's. [`umpio run`](../commands.md#umpio-run) lists the
options, the other exit codes and which agents have a headless mode.

```console
$ umpio run -e web codex --prompt-file task.md --output answer.md --down
$ umpio run -e web claude --prompt-file task.md --timeout 45m
$ git diff | umpio run claude          # the prompt from stdin
```

## Before it runs unattended

- **Credentials that need no one.** 1Password's desktop app waits for Touch ID, so use refs
  that resolve on their own: `keyring:`, `env:`, `file:`, `vault://` or a 1Password service
  account ([secret refs](../configuration.md#credentials)). You can set them without a prompt,
  as in `umpio agent add claude --credential oauth_token=<ref>` and
  `umpio repo auth acme/api --access push --token <ref>`.
- **Access up front.** An agent that hits a blocked host asks you and waits, so give the env the
  presets and rules the task needs. A trial run lists what the gate denied, and `--timeout`
  ends a run that waits anyway.
- **A login inside, done once.** An agent that logs in inside the env (`login_inside`) needs
  that login done by hand first, so open `umpio shell` and start the agent there.

## The agent's changes in your folder

The agent works on the env's copy, and what it changed reaches your folder by `git push` from
the env or by a pull:

|                                  |                                                                                     |
| -------------------------------- | ----------------------------------------------------------------------------------- |
| `umpio run … --pull`             | `umpio pull` after the agent: written after your yes, nothing without a terminal    |
| `umpio run … --dangerously-pull` | after the agent the env stops, and its files are written with nobody reviewing them |
| `umpio pull --on-stop on`        | every stop of this env does that from now on; `off` ends it                         |

```console
$ umpio run -e web claude --prompt-file task.md --dangerously-pull
pulled 2 file(s) from `web` into ~/dev/web
…
held back for your review:
  vite.config.ts — a tool's config that is code: editors and dev servers load it
`umpio up -e web`, then `umpio pull -e web` reviews what was left
```

An unattended pull writes only the files that the env changed and you didn't. It holds back
conflicts, deletions and anything a tool here runs by itself, which covers what `umpio pull`
holds back, executables, tool configs that are code, manifests, `.gitignore` and the
repository's hooks folder. The complete list is `decide()` in
[cli/src/autopull.rs](../../cli/src/autopull.rs), and the threat model says
[why](../../SECURITY.md#unattended-pulls). So a change that adds a dependency lands without its
manifest. The run then exits with 75, as `umpio down` does, and even with `--rm` the env is
kept for the review.

- **Limits.** In each folder a pull writes at most 5000 files and 256 MB of changes, 64 MB a
  file, and leaves 256 MB free on the folder's disk, and the folder can hold up to a million
  files. Over any of these limits, nothing is written to that folder.
- **A merge or rebase** under way in a folder's repository (or a cherry-pick, revert or bisect)
  makes the pull leave that folder alone, and `umpio down -e web` tries again.
- **What git ignores** stays in the env, so have the agent write its results somewhere git
  doesn't ignore.
- **A run cut short** (Ctrl-C, `--timeout`, a killed `umpio run`) pulls nothing, and the env's
  stops pull nothing either until a reviewed `umpio pull`.
- **A pull cut short** (a crash, a power cut) was journaled before its first write, so the next
  command removes its half-written files and says how many had landed.

Anything that watches your folder, such as a dev server, a test watcher or a language server,
runs the sandbox's code the moment it lands. Stop the watchers, or use `--pull`.

## A one-off env

`--rm` removes the env when the run ends, unless the env holds work that no remote has. In that
case the env is kept, stopped, and the run says what it holds. `--rm --yes` removes it anyway
([the cases](../commands.md#umpio-run)).

## Leftover envs

`umpio prune --envs` clears out the envs that stayed anyway. After one question (`--yes` in a
script) it removes stopped envs that nobody used for 30 days and keeps those that hold work
([the cases](../commands.md#umpio-prune---envs)).

```console
$ umpio prune --envs --match 'job-*' --older-than 7d
```

## Several at once

To run several tasks at the same time, give each one an env of its own. Envs share no files
or network, and a run in one env never waits for a run in another. A folder on your machine
can belong to only one env, so for tasks side by side the envs clone the repository inside
instead, and each task pushes its work as a branch.

```sh
#!/bin/sh
# ~/jobs/batch.sh: every task in ~/jobs/tasks at once, each in a fresh env
cd ~/jobs || exit 1
for task in tasks/*.md; do
  env=job-$(basename "$task" .md)
  umpio init acme/web --name "$env" --agent claude \
    --credential oauth_token=keyring:umpio/claude --yes --no-up &&
    umpio repo auth -e "$env" acme/web --access push --token keyring:umpio/github &&
    umpio run -e "$env" claude --prompt-file "$task" --timeout 1h --rm \
      --output "out/$env.md" &
done
wait
```

A fresh env installs its toolchains before the agent starts, and that takes most of its
first start. If you run tasks often, keep the envs instead: create them once and end each
run with `--down` rather than `--rm`, and they start again in a few seconds. A kept env still
holds whatever its last task left behind, so have every task start its branch from
`origin/main`.

| Measured on an M4 Pro with Apple's `container`, a Rust and Node project | one env | four at once |
| ----------------------------------------------------------------------- | ------- | ------------ |
| first start, with the toolchains installed                              | 23 s    | 51 s         |
| start again                                                             | 5.7 s   | 9.5 s        |
| memory while idle (the env's VM and its gate's)                         | 275 MB  | 1.1 GB       |

Each env also keeps its own toolchains on disk (1.7 GB for this project) along with its
build output, and the agent itself needs memory while it works. One install can have at most
127 envs, and on podman they all share umpio's VM and its disk of up to 100 GB, which
`umpio doctor` reports on. In practice that means a few dozen agents on one machine. For
more than that, spread across several machines, a CI system or a cloud sandbox is the better
tool.

## Smaller requests

A [model server](model-servers.md) reads every request's system prompt and tools before it
answers. Arguments that apply only to `umpio run` can trim both
([arguments](agent-settings.md#arguments)):

```toml
[agents.claude]
headless_args = ["--bare", "--tools", "Bash,Read,Edit"]
```

`--bare` leaves out Claude Code's hooks, skills, plugins, MCP servers, memory and CLAUDE.md, and
`--tools` leaves out the tools a job doesn't use. `--bare` needs an `api_key` or a model server.

## Examples

**A value for a script.** Ask for the bare answer, and check the exit code.

```sh
count=$(umpio run claude --prompt "How many rows of data/orders.csv have \
  status=failed? Print only the number.") || exit 1
```

**A feature through to a pull request.** The env needs the repo in its GitHub credential's
`repos`. The gate refuses pushes to protected branches, so the prompt names a branch.

```markdown
<!-- task.md -->

Add CSV export to the reports page (issue #142).

1. Work on a new branch `feat/csv-export` from `main`.
2. Implement it with tests; run the test suite until it passes.
3. Commit, push the branch and open a pull request with `gh pr create`, its body
   summarizing the change and how it was tested.
```

```console
$ umpio run -e web claude --prompt-file task.md --down
```

In a [multi-repo env](multi-repo.md) the same prompt can change several repos and open a pull
request in each.

**On a schedule.** cron, or a CI runner with umpio set up, runs it like any other command. Keep
the command in a script, because cron treats `%` specially.

```sh
#!/bin/sh
# ~/jobs/weekly-deps.sh, from cron: 0 6 * * 1 ~/jobs/weekly-deps.sh
umpio run -e web claude --down --timeout 1h \
  --output "$HOME/jobs/deps-$(date +%F).md" \
  --prompt "Update the npm dependencies that have patch releases, run the tests, and open
  a pull request with what changed."
```

## Merging on its own

The gate refuses merges, so a pull request from the sandbox waits for you
([why](../../SECURITY.md#github)). To let the agent turn on GitHub's auto-merge, allow the
mutation behind `gh pr merge --auto`:

```toml
[credentials.github]
graphql_mutations = ["createPullRequest", "updatePullRequest", "enablePullRequestAutoMerge"]
```

The repository needs "Allow auto-merge" turned on, the token needs Contents and Pull requests
write, and the prompt ends with `gh pr merge --auto --squash`. Keep a required review in the
branch protection, because without one, code the sandbox wrote reaches `main` with only CI
checking it.
