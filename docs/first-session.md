# A first session: from folder to pull request

The [README](../README.md) is the overview, and the [guides](guides/README.md) go step by step.

## 1. Make an env for a project

```console
$ cd ~/dev/my-app
$ umpio init
env `my-app` from ~/dev/my-app
  workspace  copy: the env works on its own copy; changes leave by git push or `umpio pull`
  isolation  gVisor: its own user-space kernel (builds about 1.6× slower)
  presets    debian, github, github-releases, toolchains, npm (package.json)
  toolchains node 24 (.nvmrc)
             installed by mise in the env; the project's files keep deciding versions

Create it? [Y/n/c = customize]
```

`init` reads the folder before it creates anything. Answering `Y` copies the folder into the
env, git history included, and starts the env. Your folder stays as it was.

## 2. Give it credentials, without giving them to it

The first `up` asked what the env may do with the folder's remote. To let the env push and open
pull requests, make a fine-grained GitHub token for this repository only, then run the command
below and answer "Read and push":

```console
$ umpio repo auth you/my-app
```

The env's file keeps a reference to the token, and the token itself goes to the vault, outside
the sandbox. Inside the sandbox, `GH_TOKEN` is a placeholder. The gate adds the real token to
requests for `you/my-app` and refuses pushes to `main` and `master`. `umpio agent add claude`,
the next step, asks for Claude Code's token the same way.
[Changing an env](guides/changing-an-env.md) covers other changes.

`umpio ui` shows each credential an env has, but never its value:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/vault-dark.png">
  <img alt="umpio ui: vault unlocked, the env's credential bound to its host, request allowed" src="screenshots/vault-light.png">
</picture>

## 3. Let an agent work

```sh
umpio agent add claude          # installs Claude Code in the env
umpio agent run claude --yolo   # no permission prompts: the sandbox is the boundary
```

Ask Claude Code to fix something small and open a pull request. To do it yourself instead,
`umpio open` attaches Zed, VS Code or Cursor over SSH, and `umpio shell` opens a terminal.

## 4. Run it and open it

Start the project in the env's terminal as usual. When `yarn dev` prints
`http://localhost:5173/`, the link opens the app on your machine, because umpio forwards each
port that a server in the env listens on ([ports](how-it-works.md#ports)).

`umpio ui` has a terminal too (⌘J), which keeps running when the page reloads, and ⇧⌘P lists
everything the UI can do:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/terminal-dark.png">
  <img alt="umpio ui: a shell in the env, where the gate's answer to a host no rule allows names the request that works" src="screenshots/terminal-light.png">
</picture>

## 5. See what it reached

`umpio ui` (or `umpio egress`) lists every host the env tried, with npm and GitHub allowed and
anything else blocked, and a scoped allow next to each blocked host. One click lets a host
through, for an hour if you like:

<img alt="umpio ui: example.com allowed for one hour after the earlier block" src="screenshots/egress-allowed.png">

An agent that needs a host asks for it with `sandbox request`. Only you can approve the
request, with `umpio approve` or in `umpio ui`, and you can grant less than the agent asked for
([what it may ask](commands.md#inside-the-sandbox)).

For a project whose needs you don't know yet, `umpio init --open` lets the env reach any HTTP(S)
host for an hour and logs every request. `umpio egress keep` then turns what the env reached
into presets or rules.

## 6. Bring files back and stop

`umpio pull` brings the env's changes to your folder, but holds back git hooks and other files
that tools on your machine would run. `umpio down` stops the env, and an env also stops by
itself when idle. `umpio up` brings it back.
