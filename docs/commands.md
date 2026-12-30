# Commands

The [README](../README.md) is the overview, and the [guides](guides/README.md) go step by step.

Commands act on the env of the current folder, and `-e NAME` picks another. Like every option,
`-e` can go anywhere after the command, as in `umpio status -e web` or
`umpio repo -e web add ./api`. An env cloned from a remote has no folder on your machine, so
commands for it always take `-e`. `umpio init` reads its argument as a folder when it could be
one (the path exists, its parent exists, or it starts with `.`, `/` or `~`), and otherwise as a
remote: `owner/repo` on GitHub, an `https://` or `ssh://` URL, or `user@host:path`.

| you want                                                                         | run                                                                                                                                                       |
| -------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| umpio set up: a container runtime, its VM and the images                         | `umpio setup` (`--runtime container`)                                                                                                                     |
| a newer umpio                                                                    | `umpio upgrade` (`--check`)                                                                                                                               |
| every env's egress through your company's proxy, and its login                   | `umpio proxy set http://proxy.corp.example:8080`<br>`umpio proxy login`<br>`umpio proxy`<br>`umpio proxy off` (`--login`)                                 |
| an env for a folder, copied in                                                   | `umpio init [DIR]`                                                                                                                                        |
| an env for a folder mounted, not copied: both ways, unreviewed                   | `umpio init ~/dev/site --mount`                                                                                                                           |
| an env for a remote, cloned inside; run again, it finds that env                 | `umpio init acme/web`<br>`umpio init git@gitlab.com:acme/web.git --branch dev`                                                                            |
| a new project (the folder is created)                                            | `umpio init ~/dev/new-app`                                                                                                                                |
| related repositories beside it: a folder copied in, or a remote cloned           | `umpio init --repo ~/dev/api --repo acme/web`<br>`umpio repo add acme/lib`<br>`umpio repo list`<br>`umpio repo rm lib`                                    |
| an env of repositories only, with no folder of its own                           | `umpio init --virtual --name platform --repo acme/web`                                                                                                    |
| what the env may do with a repo: fetch, read or push                             | `umpio repo auth acme/api`                                                                                                                                |
| the team's `umpio.toml`: review, apply, ignore, answer its needs, or draft one   | `umpio project`<br>`umpio project apply`<br>`umpio project ignore`<br>`umpio project needs`<br>`umpio project suggest`                                    |
| the env's file, edited and applied, or every setting it applies                  | `umpio edit`<br>`umpio config show --origin`                                                                                                              |
| every env, or one env's state, ports, credentials and rules                      | `umpio list`<br>`umpio status`                                                                                                                            |
| the web UI                                                                       | `umpio ui`                                                                                                                                                |
| your editor, or a shell                                                          | `umpio open`<br>`umpio open --with code`<br>`umpio shell`                                                                                                 |
| what the sandbox tried to reach                                                  | `umpio egress --since 10m`<br>`umpio egress --denied`<br>`umpio egress --follow`                                                                          |
| what a project needs: open egress for a while, then keep what it reached         | `umpio egress open --for 2h`<br>`umpio egress --unruled`<br>`umpio egress keep`<br>`umpio egress close`                                                   |
| to allow a host (read-only unless `--write`)                                     | `umpio allow docs.rs --for 1h`<br>`umpio allow api.example.com --write --path '/v1/**'`<br>`umpio allow db.example.com --port 5432 --tunnel`              |
| a host on your network or VPN, or one whose certificate an internal CA signed    | `umpio allow git.corp.example --private`<br>`umpio allow nexus.corp.example --ca ~/certs/corp-ca.pem`                                                     |
| to see or remove rules                                                           | `umpio status`<br>`umpio revoke <id-or-host>`                                                                                                             |
| to answer access requests from inside, as asked or narrowed                      | `umpio requests` (`--follow` waits)<br>`umpio approve 3 --for 1h`<br>`umpio approve 3 --read --path '/v1/**'`<br>`umpio reject 3 --note 'use the mirror'` |
| an agent (installed on first run)                                                | `umpio agent run claude --yolo`<br>`umpio agent list --available`                                                                                         |
| another credential for an agent, or a login inside                               | `umpio agent auth claude`                                                                                                                                 |
| an agent on one prompt, for a script or a schedule                               | `umpio run claude --prompt-file task.md` ([below](#umpio-run))                                                                                            |
| no way to root for the env's user, or sudo back                                  | `umpio sudo off`<br>`umpio sudo on`                                                                                                                       |
| Docker inside the env: compose, Testcontainers ([guide](guides/docker.md))       | `umpio docker on`<br>`umpio docker off`<br>`umpio init --docker`                                                                                          |
| environment variables: a plain value, or a secret the code reads                 | `umpio var set RUST_LOG=debug`<br>`umpio var set DATABASE_URL`<br>`umpio var`                                                                             |
| a private package feed                                                           | `umpio feed add <feed URL>`<br>`umpio feed`                                                                                                               |
| a folder of this machine or another env's, kept live; nothing goes back          | `umpio share add ~/Recordings`<br>`umpio share add -e prod pipeline`                                                                                      |
| a folder of this machine itself, both ways: only into an env you trust with it   | `umpio share add ~/dev/site --mount`                                                                                                                      |
| an API the env's code calls, its token outside the env                           | `umpio server add http://localhost:9000`                                                                                                                  |
| a dev server in your browser                                                     | run it: its port is forwarded to localhost here (`umpio status` lists it)<br>`umpio forward 8080:5173` (to another local port)                            |
| work out: push from the env, or copy files back                                  | `git push`<br>`umpio pull`                                                                                                                                |
| an agent's changes in your folder when its env stops, with nobody reviewing them | `umpio pull --on-stop on`<br>`umpio run --dangerously-pull`                                                                                               |
| image or config changes applied (volumes are kept)                               | `umpio up --recreate`                                                                                                                                     |
| a fresh home: dotfiles, shell history, agents' logins and state, toolchains      | `umpio reset-home`                                                                                                                                        |
| to stop an env, or delete it with its volumes and config (your folder stays)     | `umpio down` (`--all`: every env)<br>`umpio rm`                                                                                                           |
| an env in another install or on another machine, in one file                     | `umpio export` (`--no-home`)<br>`umpio import web.umpio.tar`                                                                                              |
| the env back after a reboot or an idle stop                                      | `umpio up` (`--all`: every env)<br>`umpio vault unlock`                                                                                                   |
| a secret you rotated, in use                                                     | `umpio vault reload` (`-e <env>` for one env's)                                                                                                           |
| the gate's log, the background watcher's, or what the env's installs printed     | `umpio logs`<br>`umpio logs watcher`<br>`umpio logs installs -f`                                                                                          |
| what the env installs, whether it holds each, and why an install failed          | `umpio installs`                                                                                                                                          |
| what installs and clones print as they come, instead of a spinner                | `o` while one runs<br>`-v` on any command (`umpio up -v`)                                                                                                 |
| what each env takes on disk, and how full the disk that holds them is            | `umpio status --size`<br>`umpio list --size`<br>`umpio doctor`                                                                                            |
| the space superseded images take, back on this machine (volumes stay)            | `umpio prune`                                                                                                                                             |
| stopped envs nobody has used for a while, removed                                | `umpio prune --envs` ([below](#umpio-prune---envs))                                                                                                       |
| to check isolation, or a bug report with secrets taken out                       | `umpio doctor`<br>`umpio doctor --report`                                                                                                                 |
| config files in an older format rewritten                                        | `umpio doctor --fix`                                                                                                                                      |
| what a command shows, as JSON for a script                                       | `umpio list --json`<br>`umpio status --json`<br>`umpio requests --json`<br>`umpio egress --json`                                                          |
| the policy the gate has                                                          | `umpio status --policy-json`                                                                                                                              |
| to uninstall everything umpio made (the binary stays)                            | `umpio uninstall`                                                                                                                                         |

`umpio approve` narrows a request with `--read`, `--method`, `--path`, `--host` (one host of a
wildcard or range) or `--inspect` (a tunnel inspected). `--private` grants a host on your
network or VPN, and `--force` accepts the rule's risks without asking.

## `umpio run`

`umpio run` runs an agent on one prompt with no one at the terminal. It brings the env up
without asking anything, installs the agent if the env lacks it, and runs the agent's headless
mode ([which agents have one](agents.md)) with the agent's permission prompts off. Progress
goes to stderr and the answer to stdout.

```console
$ umpio run claude --prompt "Summarize what changed on main this week"
$ umpio run -e web codex --prompt-file task.md --output answer.md --down
$ umpio run -e web claude --prompt-file task.md --timeout 45m --dangerously-pull
```

| option                      | what it does                                                                                 |
| --------------------------- | -------------------------------------------------------------------------------------------- |
| `--prompt`, `--prompt-file` | the prompt; without either, stdin                                                            |
| `--output FILE`             | the answer to a file here instead of stdout                                                  |
| `--timeout 30m`             | stops the agent and all it started, counted from the agent's start: SIGTERM, SIGKILL 10 s on |
| `--down`                    | stops the env after the run                                                                  |
| `--rm`                      | removes the env after the run, as `umpio rm` does, unless it holds work (below)              |
| `--rm --yes`                | removes it whatever it holds                                                                 |
| `--pull`                    | then `umpio pull`: written after your yes; without a terminal, nothing                       |
| `--dangerously-pull`        | then stops the env and writes its files into your folder unreviewed                          |
| `--pull-report FILE`        | what that unattended pull did, as JSON, with every file name                                 |
| `-- ARGS`                   | arguments for the agent, after the env's `args` and `headless_args`                          |

| exit code   | when                                                                             |
| ----------- | -------------------------------------------------------------------------------- |
| the agent's | the agent finished                                                               |
| 124         | the agent ran past `--timeout` and was stopped (as `timeout(1)` exits)           |
| 130         | Ctrl-C stopped it                                                                |
| 75          | the agent succeeded, and its unattended pull left something out                  |
| 1           | umpio itself failed, the reason on stderr: the env didn't come up, no credential |

- After the run, stderr lists what the gate denied while the agent ran, leaving out what a
  `[[mute]]` hides.
- Ctrl-C stops the agent as `--timeout` does, and a second Ctrl-C stops it without waiting. An
  answer that can't be written stops the agent the same way. A run stopped like this pulls
  nothing, and the env keeps running unless `--down` or `--rm` is given.
- `--rm` doesn't remove an env that holds work no remote has, and leaves it stopped instead.
  That work is changed files, unpushed commits and stashes in `/workspace` and in each repo,
  and, for an env with a folder on your machine, the files that folder lacks (other than what
  its `.gitignore` ignores). On a terminal, `--rm` asks.
- With `--dangerously-pull`, `--rm` removes the env only if every file landed, with nothing
  held back, in conflict, refused or unread. In that case the env's changed files and its
  commits on the checked-out branch don't keep it, but stashes and other branches still do.
- The last unattended pull's report stays in the data folder, as `pulls/<env>/report.json`.

What an unattended pull writes and what it holds back is in
[unattended pulls](../SECURITY.md#unattended-pulls), and [headless runs](guides/headless.md)
walks through unattended runs step by step.

## `umpio prune --envs`

```console
$ umpio prune --envs --match 'job-*' --older-than 7d
```

By default, `umpio prune --envs` removes the stopped envs that nobody has used for 30 days, the
way `umpio rm` removes one. It lists them first and asks one question.

- **Used** means started, running something (a shell, an agent, an editor session or a dev
  server, which is what `idle_stop` goes by) or stopped. `umpio list` shows each env's last use
  under USED.
- **Which.** `--older-than` sets the age (`7d`, `12h`, or `0d` for every stopped env), and
  `prune_after` in `config.toml` sets its default. `--match` takes the names that a shell
  pattern matches whole (`*`, `?`, `[a-z]`, `[!a-z]`), and case matters. A running env is
  never removed.
- **Work stays.** An env that holds work found nowhere else is listed with that work and kept.
  The work is what `umpio rm` names (changed files, unpushed commits, stashes) as found when
  the env stopped, plus the files its folder on your machine lacks. An env whose stop went
  unseen counts as holding work until it is started and stopped again. `--with-work` removes
  these envs too.
- **As listed.** An env that was started, used or stopped after the list was made stays, and
  so does one that another command is starting or pulling.
- **In a script.** `--yes` skips the question. Without a terminal and without `--yes`, the envs
  are only listed with the command that removes them, and the exit code is 1. An env that can't
  be removed doesn't stop the rest from going, and the exit code is 1.
- Envs from before 0.7.0 show `unknown`, and their age counts from when their config or state
  was last written.

## Inside the sandbox

In an env, `sandbox status` shows the policy, and `sandbox request` asks you for a host, a port
or tunnel, a package or tool, a variable, or a push that changes a workflow
(`sandbox request --help` has each form). Only you can approve a request, and you do it on the
host ([notifications](configuration.md#notifications)).

Below, a request for a tool is approved in `umpio ui`:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/install-request-dark.gif">
  <img alt="umpio ui: a shell in the env lacks toilet and asks for it with sandbox request; the request is approved in the UI, the install prints in the panel's output, and back in the terminal toilet prints umpio in large letters" src="screenshots/install-request-light.gif">
</picture>
