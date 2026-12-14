# Agents and model providers

For each agent, model provider and cloud API, this page lists what it reaches, what it is
denied on purpose, and what is verified. The profiles are data in
[`shared/agents`](../shared/agents) and [`shared/providers`](../shared/providers).

| agent              | command    | credential                                                  | verified                                       |
| ------------------ | ---------- | ----------------------------------------------------------- | ---------------------------------------------- |
| Claude Code        | `claude`   | Claude subscription token (`claude setup-token`) or API key | run with a real account                        |
| OpenCode           | `opencode` | Anthropic, OpenAI, OpenRouter or Gemini API key             | installed; run against a stand-in model server |
| Codex              | `codex`    | OpenAI API key, or a ChatGPT login inside                   | installed                                      |
| GitHub Copilot CLI | `copilot`  | fine-grained token with Copilot Requests                    | untested                                       |
| Antigravity CLI    | `agy`      | Google account, signed in inside the env                    | run with a real account                        |

[ROADMAP.md](../ROADMAP.md) lists what is left to verify.

| agent           | `[agents.<name>]` sets                               | `umpio run` starts                                                              |
| --------------- | ---------------------------------------------------- | ------------------------------------------------------------------------------- |
| Claude Code     | `model`; `effort`: low, medium, high, xhigh          | `claude <args> -p --dangerously-skip-permissions --output-format text <prompt>` |
| Codex           | `model`; `effort`: minimal, low, medium, high, xhigh | `codex exec <args> --dangerously-bypass-approvals-and-sandbox <prompt>`         |
| OpenCode        | `model`                                              | `opencode run <args> <prompt>`                                                  |
| Copilot CLI     |                                                      | `copilot <args> -p <prompt> --allow-all-tools`                                  |
| Antigravity CLI |                                                      | none: it has no headless mode in umpio                                          |

`<args>` are the env's `args`, then `headless_args`, then what follows `--`
([agent settings](guides/agent-settings.md)).

## How an agent is set up

`umpio agent add <agent>` (or the first `umpio agent run <agent>`) adds the agent to the env's
`agents`, and `up` installs it inside the env, with its download hosts open only for that
install. Then umpio sets the agent up for the sandbox:

- The agent's user-level instructions become a link to the briefing (`/opt/umpio/AGENTS.md`),
  which tells the agent that egress is filtered and how to ask you for access. If you already
  have a user-level instructions file, it gets a line pointing at the briefing instead.
- The sandbox MCP server (`sandbox mcp`) is registered with the agent, which reads the policy
  and files access requests through it.
- Variables turn off the agent's auto-update and telemetry, where it has them.
- Hooks, added beside any you set, report the agent's state as OSC 7501 (the Program Status
  Protocol, which some terminals show) and to umpio's notifications and UI. Claude Code reports
  working, blocked on a permission or an MCP form, done at the end of a turn, and idle once its
  session ends. Codex reports done.

`--yolo` maps to the agent's flag for skipping permission prompts, where it has one. After the
agent's first run, its command works in any terminal of the env.

### What `up` writes

Every `up` copies your files from `~/.config/umpio/home/`
([your settings](guides/your-settings.md)), then merges the keys below into the same files and
keeps the rest. Set these keys through umpio, not in your files:

| file                               | `up` writes                                                                                                                         | when                        |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- | --------------------------- |
| `~/.claude.json`                   | `hasCompletedOnboarding`, `hasSeenAutoDefaultNotice`, `projects./workspace.hasTrustDialogAccepted`, `mcpServers.umpio-sandbox`      | always                      |
| `~/.claude/settings.json`          | `skipDangerousModePermissionPrompt`; an entry in `hooks` `UserPromptSubmit`, `PostToolUse`, `Notification`, `Stop` and `SessionEnd` | always                      |
|                                    | `model`, `effortLevel`                                                                                                              | `[agents.claude]` sets them |
|                                    | `model`; `ANTHROPIC_*` and `CLAUDE_CODE_MAX_CONTEXT_TOKENS` under `env`                                                             | it starts on a model server |
| `~/.codex/config.toml`             | `[mcp_servers.umpio-sandbox]`                                                                                                       | always                      |
|                                    | `notify`                                                                                                                            | you set none                |
|                                    | `model`, `model_reasoning_effort`                                                                                                   | `[agents.codex]` sets them  |
|                                    | `model_providers.umpio-<name>`, `profiles.umpio-<name>`, `profiles.cloud`, `profile`, `model_context_window`                        | the env has model servers   |
| `~/.config/opencode/opencode.json` | `mcp.umpio-sandbox`                                                                                                                 | always                      |
|                                    | `model`                                                                                                                             | `[agents.opencode]` sets it |
|                                    | `provider.umpio-<name>`                                                                                                             | the env has model servers   |
| `~/.copilot/mcp-config.json`       | `mcpServers.umpio-sandbox`                                                                                                          | always                      |
| `~/.gemini/config/mcp_config.json` | `mcpServers.umpio-sandbox`                                                                                                          | always                      |

## Credentials

umpio reads a provider credential on your machine and keeps it in the vault's memory. The gate
adds it to the agent's requests to that provider, while the agent gets a placeholder of the
right format. A credential pasted into the OS keychain is kept as
`keyring:umpio/<provider>.<kind>`. `umpio agent auth -e <env> <agent>` asks for it again, and
`--credential KIND=REF` sets it without a terminal
([agent settings](guides/agent-settings.md#credentials-without-the-prompt)). OpenCode can have a
credential for several providers.

`login_inside = true` has the agent sign in itself and keep the session in the env's home, where
any code in the sandbox can read it. A provider that allows a login inside opens its sign-in
hosts for it, and `up` warns. On a terminal, umpio sets `login_inside` only when you pick it.
Without a terminal (`init --yes`, a script, the UI), an agent with no credential gets it until
`umpio agent auth` replaces it.

| provider      | hosts the credential goes to                                                                                                   | kinds                                  | where to get one                                                                      |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------- | ------------------------------------------------------------------------------------- |
| `anthropic`   | `api.anthropic.com`                                                                                                            | `oauth_token`, `api_key`, login inside | `claude setup-token` on your machine (Claude plan); platform.claude.com (API billing) |
| `openai`      | `api.openai.com` (over WebSocket only with server tools)                                                                       | `api_key`, login inside                | platform.openai.com/api-keys; a ChatGPT plan only through login inside                |
| `openrouter`  | `openrouter.ai` `/api/**`                                                                                                      | `api_key`                              | openrouter.ai/keys                                                                    |
| `gemini`      | `generativelanguage.googleapis.com`                                                                                            | `api_key`                              | aistudio.google.com/apikey                                                            |
| `mistral`     | `api.mistral.ai`                                                                                                               | `api_key`                              | console.mistral.ai/api-keys                                                           |
| `groq`        | `api.groq.com`                                                                                                                 | `api_key`                              | console.groq.com/keys                                                                 |
| `copilot`     | `api.githubcopilot.com` and its `individual`, `business`, `enterprise` hosts; `api.github.com` `/copilot_internal/**`, `/user` | `token`                                | github.com/settings/personal-access-tokens (fine-grained, Copilot Requests)           |
| `antigravity` | none: sign-in only                                                                                                             | login inside                           | a Google account                                                                      |

The gate refuses these endpoints and requests on purpose:

- `anthropic`: files, message batches, organization admin, skills, and managed agents (agents,
  sessions, environments, vaults, deployments, memory stores).
- `openai`: files, uploads, batches, organization, fine-tuning, vector stores.
- `gemini`: uploads, files, cached contents, batches, in any API version.
- Server tools have the provider reach the network for a request, so code in the sandbox could
  use them to send data anywhere. They are Anthropic's web fetch, MCP connector and images or
  documents by URL; OpenAI's remote MCP servers, images and files by URL, and its WebSocket
  API, whose messages the gate can't read; and Gemini's URL context, remote MCP servers and
  files by URL. `server_tools = true` under `[credentials.<provider>]` allows them.

A Google AI Pro plan doesn't pay for a Gemini API key. A key stays on the free tier, where
Google may use prompts to improve its products, until its Google Cloud project has billing.

## Cloud APIs

`[credentials.hetzner]`, `upcloud`, `digitalocean` and `cloudflare` let a cloud's CLI and
terraform provider use its API. The gate adds an API token to their requests, and the tools
read a placeholder of the shape they check. The token goes only on GET, HEAD and OPTIONS
requests unless `write = true` ([cloud APIs](guides/cloud-apis.md)).

| provider       | the token goes to                                      | placeholders                                                          | CLI        | terraform provider          |
| -------------- | ------------------------------------------------------ | --------------------------------------------------------------------- | ---------- | --------------------------- |
| `hetzner`      | `api.hetzner.cloud`, `api.hetzner.com` (Storage Boxes) | `HCLOUD_TOKEN`                                                        | `hcloud`   | `hetznercloud/hcloud`       |
| `upcloud`      | `api.upcloud.com`                                      | `UPCLOUD_TOKEN`                                                       | `upctl`    | `UpCloudLtd/upcloud`        |
| `digitalocean` | `api.digitalocean.com`                                 | `DIGITALOCEAN_ACCESS_TOKEN` (doctl), `DIGITALOCEAN_TOKEN` (terraform) | `doctl`    | `digitalocean/digitalocean` |
| `cloudflare`   | `api.cloudflare.com` `/client/v4/**`                   | `CLOUDFLARE_API_TOKEN`                                                | `wrangler` | `cloudflare/cloudflare`     |

With a Cloudflare credential, Wrangler also runs with `WRANGLER_SEND_METRICS=false` and
`WRANGLER_SEND_ERROR_REPORTS=false`. The gate denies these hosts on purpose, and the CLIs work
without them:

| host                           | who calls it                          | why it stays closed                                                    |
| ------------------------------ | ------------------------------------- | ---------------------------------------------------------------------- |
| `sparrow.cloudflare.com`       | wrangler's usage statistics           | telemetry, off with the variable above                                 |
| `platform.dash.cloudflare.com` | wrangler's error reports              | telemetry, off with the variable above                                 |
| `dash.cloudflare.com`          | `wrangler login`                      | the token is the login                                                 |
| `cloud.digitalocean.com`       | `doctl auth init`, `doctl auth login` | the token is the login                                                 |
| `checkpoint-api.hashicorp.com` | terraform's update check              | telemetry, off with `CHECKPOINT_DISABLE=1` from the `terraform` preset |

Two update checks are reads of public data that other presets allow. Wrangler asks
`registry.npmjs.org` (`npm`), and `doctl version` asks `api.github.com` (`toolchains`).

Four things are verified against the clients' source, but not yet against the live APIs: the
hosts, the `Authorization: Bearer` header, the variables each client reads, and the
placeholders' shape, which the clients check. Hetzner's clients check for 64 characters,
UpCloud's for `ucat_…`, and Cloudflare's for 40 to 80 letters, digits, `-` and `_`. doctl
checks for 64 characters, or 71 starting with `do`, at its prompt only. `UPCLOUD_TOKEN` wins
over a username and password, and the Go client refuses `UPCLOUD_USERNAME` or
`UPCLOUD_PASSWORD` beside it. doctl reads its variable on its `default` context only.

## Claude Code

- Claude Code installs with Anthropic's installer (`claude.ai`, `downloads.claude.ai`,
  `storage.googleapis.com`). It runs with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`,
  `DISABLE_AUTOUPDATER=1` and `CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL=1`.
  Otherwise its first start fetches its plugin marketplace from `downloads.claude.ai` and over
  SSH from `github.com`, which are both denied.
- First-run onboarding checks `platform.claude.com` `/v1/oauth/hello` whatever the credential,
  so Claude Code reaches that path too.
- A setup token carries only the `user:inference` scope, so Claude Code in the env can't read
  your plan. `/usage` then shows a cost estimate instead of session and weekly limits, and the
  default model is Sonnet, which `/model opus` or `umpio agent run claude -- --model opus`
  changes. The limits are shared with your other Claude sessions. `login_inside = true` logs in
  with full scopes instead and keeps a refresh token in the env.
- With `--bare`, Claude Code reads no subscription token, so use an `api_key` or a model server.
- The briefing goes in as managed instructions (`/etc/claude-code/CLAUDE.md`). Because the
  sandbox is the boundary, the first start skips onboarding, the auto mode notice and the
  question whether to trust `/workspace`, and with `--yolo` the bypass mode notice too. To
  commit without Claude Code's AI attribution, see
  [agent settings](guides/agent-settings.md#commits-without-ai-attribution).

## OpenCode

- OpenCode installs with its installer from `opencode.ai`, which redirects to the script on
  `raw.githubusercontent.com`. The script asks `registry.npmjs.org` for the latest version, or
  else `api.github.com`, and downloads from OpenCode's GitHub releases. OpenCode runs with
  auto-update and session sharing off (`OPENCODE_DISABLE_AUTOUPDATE`, `OPENCODE_DISABLE_SHARE`).
- OpenCode takes any of `anthropic`, `openai`, `openrouter` or `gemini`, and the questions ask
  which first.
- The model catalogue comes from `models.dev` and `models.opencode.ai`.
- OpenCode reports no state, so umpio doesn't notify for it. `--yolo` passes nothing, because
  OpenCode has no such flag.

## Codex

- Codex installs from npm (`@openai/codex`), and mise brings Node LTS for it.
- Codex takes an `openai` `api_key`. With `login_inside = true` it signs in with ChatGPT
  instead, which opens `auth.openai.com` and `chatgpt.com`.
- Codex streams over `wss://api.openai.com/v1/responses` before falling back to HTTPS. The gate
  refuses the WebSocket upgrade unless `server_tools = true`, but whether Codex then falls back
  is unverified.

## GitHub Copilot CLI

- Copilot CLI installs from npm (`@github/copilot`) and runs with `COPILOT_AUTO_UPDATE=false`.
- The credential is a fine-grained personal access token with the Copilot Requests account
  permission and no repository access. Its placeholder is `COPILOT_GITHUB_TOKEN`, which the CLI
  reads before `GH_TOKEN` (set by a GitHub credential).
- The gate adds the token on the Copilot API hosts and on GitHub's `/copilot_internal/**` and
  `/user`, apart from a GitHub credential's repository paths.
- The briefing goes to `~/.copilot/instructions/umpio.instructions.md`, without `applyTo`
  frontmatter. Two things are not verified: that Copilot reads it, and which hosts and paths
  Copilot needs. Telemetry hosts are left denied.

## Antigravity CLI

- Antigravity CLI installs with Google's installer, which fetches the script from
  `antigravity.google`, the manifest from a Cloud Run updater
  (`antigravity-cli-auto-updater-974169037036.us-central1.run.app`) and the binary from
  `storage.googleapis.com`, and checks the binary against the manifest's SHA-512. The
  installer's `PATH` lines in the shells' rc files and its `ERROR: logging before google.Init`
  lines are harmless.
- Antigravity CLI signs in with a Google account inside the env (`login_inside = true`, its only
  kind). To sign in, run `agy` in `umpio shell` and follow the URL it prints. Its backend is
  `cloudcode-pa.googleapis.com` and `daily-cloudcode-pa.googleapis.com`, and its token comes
  from `oauth2.googleapis.com`. It also reads the signed-in profile from `www.googleapis.com`
  and its remote configuration from `aicode.googleapis.com` `/v1alpha:fetchConfig`. On
  `www.googleapis.com` only `/oauth2/v2/userinfo` and `/oauth2/v3/userinfo` are open, because
  that host serves many Google APIs.
- The CLI runs with `AGY_CLI_DISABLE_AUTO_UPDATE=1`, and the briefing goes in
  `~/.gemini/GEMINI.md`.
- A `[[mute]]` keeps the denials of these hosts out of view. The gate denies them on purpose,
  and Antigravity CLI works without them:

  | host                        | what it is                                         | why it stays closed                                                                                         |
  | --------------------------- | -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
  | `play.googleapis.com`       | usage statistics                                   | telemetry                                                                                                   |
  | `lh3.googleusercontent.com` | the account's profile picture                      | the host also serves files people upload to Google Photos, Blogger and Sites: a download route for anything |
  | `www.gstatic.com`           | static images and fonts                            | nothing a terminal needs                                                                                    |
  | the updater manifest        | an update check it makes even with auto-update off | the binary stays the version installed in the env                                                           |

## Model servers

The table lists what each agent needs of a `[servers]` entry
([model servers](guides/model-servers.md)), and what is verified:

| agent       | endpoint                                         | verified                                                                                                                        |
| ----------- | ------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------- |
| Claude Code | `/v1/messages`                                   | with a server on this machine (MTPLX, and a stand-in): `claude -p` reached it through the gate, its token added over plain HTTP |
| Codex       | `/v1/responses`, the Responses API, its only one | the config is written as unit tests expect; not run against a server                                                            |
| OpenCode    | `/v1/chat/completions`                           | with a stand-in server: `opencode run` reached it through the gate                                                              |

Claude Code has only Claude models' context windows built in and assumes 200k for any other
model, so the server's `context` reaches it as `CLAUDE_CODE_MAX_CONTEXT_TOKENS`. It uses one
endpoint per session, so every model alias names the server's model. Codex and OpenCode get an
entry per server, under `umpio-<server>`, beside their built-in ones ([what `up`
writes](#what-up-writes)).

## Not built in

- **Gemini CLI.** Its Google sign-in finds no Code Assist project for a personal Google AI Pro
  account and falls back to asking for an API key. Antigravity CLI signs in with the same
  account, and a Gemini API key works through OpenCode.
- **Antigravity (the desktop IDE)** runs on your machine and is not installed in an env.

## Adding an agent

An agent is a file in `shared/agents/` that holds `command`, the `yolo` flags, `prompt_flags` a
`umpio.toml` may not pass, `providers`, the `install` commands and their `install_hosts`,
`tools` it needs from mise, `env`, `briefing` paths, the `mcp` registration kind, its
`headless` command line, `[[first_run]]` answers, `[[status]]` hooks, `[settings.<option>]`,
`[model_server]` and `[[rule]]`s for hosts it reads besides its provider. A provider is a file
in `shared/providers/` that holds its `host` (and `also` hosts with their paths), the credential
kinds and how each is placed, `[[deny]]`d endpoints, server tools, and `login_hosts` for a login
inside. Presets and rules use exact hosts, and the profile tests reject risky wildcards.
