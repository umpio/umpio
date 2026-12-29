<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo/umpio-dark.svg">
    <img alt="umpio: what happens in umpio stays in umpio." src="docs/logo/umpio-light.svg" width="540">
  </picture>
</p>

umpio is a sandbox for dependencies and coding agents that feels like working locally. Your
editor attaches over SSH, dev servers answer at localhost, and toolchains install from the
project's version files. You choose which hosts the sandbox can reach, and your tokens stay in
a vault outside it.

<p align="center">
  <img alt="umpio setup, umpio init in umpio's own folder, Claude Code adding a splash in a shell of the env, the change pulled back, and umpio setup opening with it" src="docs/casts/hello.gif" width="900">
</p>

## Why

A malicious package runs as you, with access to SSH keys, tokens and every other repository
on the machine. Coding agents run more code, faster, and often with their permission prompts
off. In umpio they get the project and whatever you share with them, and nothing more.

## Features

### A sandbox per project, away from your machine

Each project runs in a separate sandbox with a copy of its folder. The home folder, SSH keys
and other repositories stay on your machine.

- Under podman the sandbox runs on gVisor, a user-space kernel, and on Apple's `container`
  each sandbox is a VM ([platforms](docs/how-it-works.md#platforms)). You can also take root
  away inside ([sudo](docs/configuration.md#sudo)).
- A repository you don't trust can be cloned inside, and nothing in it runs until you say yes
  ([guide](docs/guides/untrusted-repo.md)).
- Other folders can be shared in, either copied and kept up to date or mounted
  ([guide](docs/guides/shares.md)).
- Work comes back through `umpio pull`, which shows you the changes before it writes them, or
  by `git push` to the repositories you named
  ([first session](docs/first-session.md#6-bring-files-back-and-stop)).

### You decide what the sandbox can reach

Every request from the sandbox goes through its gate. You allow hosts, methods and paths, and
the sandbox can write only where you say ([how it works](docs/how-it-works.md)).

- `umpio egress` and the web UI show every attempt, allowed or blocked
  ([first session](docs/first-session.md#5-see-what-it-reached)).
- You can open egress for a while, then keep only what the project reached. When code inside
  asks for access, you approve the request as it is or narrow it first
  ([commands](docs/commands.md)).
- Hosts on your network or VPN work too, and so do internal CAs
  ([CAs](docs/configuration.md#cas)).
- Behind a company's HTTP proxy, envs reach the internet through it, with your login
  ([guide](docs/guides/company-proxy.md)).
- The gate refuses pushes to protected branches and tags, and a change to CI goes out from
  your machine instead ([guide](docs/guides/workflow-push.md)).

### Use your tokens without handing them over

umpio keeps your tokens in a vault outside the sandbox and adds them to the requests you allow,
so code inside gets only placeholders.

- Tokens can come from 1Password, the system keychain or OpenBao
  ([credentials](docs/configuration.md#credentials)).
- A git token reaches only the repositories you named, and an SSH key never leaves the vault
  ([git](docs/configuration.md#git)).
- Hetzner, UpCloud, DigitalOcean and Cloudflare tools get their tokens from the vault
  ([guide](docs/guides/cloud-apis.md)), and Azure tools sign in through a managed identity
  ([guide](docs/guides/azure.md)).
- Private package feeds ([guide](docs/guides/package-feeds.md)) and any API the project's code
  calls ([guide](docs/guides/servers.md)) get their tokens from the vault as well.
- Plain variables, and secrets that the code has to read itself, are set per env
  ([guide](docs/guides/env-vars.md)).

### Let agents run unattended

Claude Code, Codex, OpenCode, GitHub Copilot CLI and Antigravity CLI install on first run.
Because the sandbox is the boundary, they can work with their permission prompts off
([agents](docs/agents.md)).

- Each agent is briefed on the sandbox and gets an MCP server for reading the policy and asking
  you for access ([how](docs/agents.md#how-an-agent-is-set-up)).
- A desktop notification tells you when an agent finishes or is waiting for you
  ([notifications](docs/configuration.md#notifications)).
- A headless run takes one prompt from a script or a schedule, and can go as far as a pull
  request ([guide](docs/guides/headless.md)).
- Agents can use local models on Ollama, LM Studio or any compatible server
  ([guide](docs/guides/model-servers.md)), and you set the model, effort and credentials once
  ([guide](docs/guides/agent-settings.md)).

### A dev environment that feels local

- umpio finds the toolchains in the project's version files and installs them
  ([toolchains](docs/configuration.md#toolchains)).
- Your editor connects over SSH, whether it is Zed, VS Code or Cursor
  ([editors](docs/configuration.md#editors)).
- Dev servers answer at localhost, because each port is forwarded as soon as it listens
  ([ports](docs/how-it-works.md#ports)).
- An env can run Docker inside for compose, Testcontainers and image builds, and its containers
  meet the same gate ([guide](docs/guides/docker.md)).
- `umpio ui` has a terminal that keeps running when the page reloads
  ([first session](docs/first-session.md#4-run-it-and-open-it)).
- Your shell, git and agent settings come into every env
  ([guide](docs/guides/your-settings.md)), and one env can hold several repositories
  ([guide](docs/guides/multi-repo.md)).

### For teams

- A repository's `umpio.toml` names its presets, tools and needs, which apply once each
  developer has reviewed them ([projects](docs/projects.md)).
- An organization baseline sets limits that no env can loosen, and can set the company proxy
  and CAs for every env ([baseline](docs/configuration.md#organization-baseline)).
- A whole env moves to another machine as a single file ([guide](docs/guides/moving-envs.md)).

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/umpio/umpio/main/install.sh | sh
umpio setup
```

umpio needs a container runtime, which can be Apple's `container`, podman or Docker with
Sysbox.
[Install details](docs/install.md) covers Homebrew, Scoop on Windows, a tarball and building
from source.

## Getting started

```sh
cd ~/dev/my-app
umpio init                      # an env for this folder
umpio agent run claude --yolo   # Claude Code works inside; the sandbox is the boundary
umpio open                      # your editor over SSH
umpio ui                        # what it reached and what was blocked
umpio pull                      # its changes back here, reviewed first
```

## Docs

- [A first session](docs/first-session.md): from a folder to a pull request, step by step
- [Guides](docs/guides/README.md): one task at a time
- [Commands](docs/commands.md): every command, by what you want to do
- [How it works](docs/how-it-works.md): the gate, the vault, platforms and limits
- [Agents](docs/agents.md): what each agent and provider reaches, is denied, and what is
  verified
- [Configuration](docs/configuration.md): the env's file and `config.toml`
- [Projects](docs/projects.md): the team's `umpio.toml`, folders and remotes
- [SECURITY.md](SECURITY.md): the threat model
- [CLAUDE.md](CLAUDE.md): the repo's map, for working on umpio

> A personal hobby project in beta, maintained on a best-effort basis.
