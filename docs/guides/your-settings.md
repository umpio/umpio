# Your settings in every env

Shell config, git aliases, themes and agents' user settings come into every env from one folder
on this machine. An agent's model, effort and arguments belong in the env's config instead, as
[Agent settings](agent-settings.md) describes.

## How it works

The folder `~/.config/umpio/home/` mirrors an env's home. Every `umpio up` copies each file in
it to the same path in the env's home, and `umpio setup` creates the folder.

```text
~/.config/umpio/home/
  .zshrc
  .gitconfig
  .tmux.conf
  .config/zellij/config.kdl
  .claude/settings.json
  .claude/CLAUDE.md
```

- A running env takes an edit when you run `umpio up -e <env>`, and keeps running.
- The copy overwrites the file in the env, and a change made there lasts until the next `up`,
  so edit on this machine. A file removed from the folder stays in the envs, so delete it there
  too.
- Symlinks are followed, so a link into a dotfiles repository copies what it points at. `.git`
  folders are skipped.
- Files only go in, and nothing an env wrote is copied back.
- Code in the sandbox can read every file copied from the folder, so keep out tokens,
  credential helpers and rc files that export secrets. A value the env needs goes through
  `umpio var` or a credential ([Environment variables](env-vars.md)).
- Copy config, not programs. Install a tool inside the env (`mise use -g <tool>`), where it is
  built for the env's system.

## Shell and prompt

The shell's rc files (`.zshrc`, `.config/fish/`) go in the folder and override the image's
system-wide defaults ([Shell](../configuration.md#shell)).

A prompt program is installed in each env but configured once, in `.config/starship.toml` for
example. Start it only where it is installed, so that a new env's shell opens without an error:

```sh
command -v starship >/dev/null && eval "$(starship init zsh)"
```

Leave out lines that name this machine's paths or programs.

## Git

`.gitconfig` carries aliases and diff and merge settings:

```ini
[alias]
    st = status --short
    lg = log --oneline --graph
[pull]
    rebase = true
```

`up` sets `user.name` and `user.email` from this machine's git config, and a `[user]` section
in this file overrides them.

## Terminal workspaces

The terminal workspaces that `umpio open --with` starts run in the env and read their config
from its home:

| workspace | file                        | theme                                                             |
| --------- | --------------------------- | ----------------------------------------------------------------- |
| zellij    | `.config/zellij/config.kdl` | `theme "<name>"`, one it ships or one of `.config/zellij/themes/` |
| tmux      | `.tmux.conf`                | its `status-style` and other options                              |
| herdr     | `.config/herdr/config.toml` | `name` under `[theme]`; `terminal` follows the terminal's colors  |

```kdl
theme "gruvbox-dark"
```

Pick a theme that suits the terminal's background, because on a dark one zellij's default key
tips can be hard to read.

## Editors in the env

An editor that runs in the env gets its config the same way, so Neovim's goes in
`.config/nvim/`. Install the editor in the env (`mise use -g neovim`). Its plugins download
through the gate, and `umpio egress --denied` lists any host that was refused.

## Agents

An agent's user settings are files in the env's home, so they go in the folder. Write short ones
for the envs, because the ones on this machine tend to hold hooks and paths that exist only
here. Never copy `~/.claude.json`, a login or history.

| agent       | files                                                              |
| ----------- | ------------------------------------------------------------------ |
| Claude Code | `.claude/settings.json`, `.claude/CLAUDE.md`, `rules/`, `skills/`  |
| Codex       | `.codex/config.toml`, `.codex/AGENTS.md`                           |
| OpenCode    | `.config/opencode/opencode.json`, `.config/opencode/AGENTS.md`     |

```json
{
  "theme": "dark",
  "statusLine": { "type": "command", "command": "sh \"$HOME/.claude/statusline.sh\"" }
}
```

A script that a setting names goes in the folder too (`.claude/statusline.sh`).

Link a Claude Code plugin's folder, the one holding its `.claude-plugin/plugin.json`, into
`.claude/skills/<name>/`, and it loads as `<name>@skills-dir` in every env with nothing to
install:

```sh
ln -s ~/dev/skills/plugins/style ~/.config/umpio/home/.claude/skills/style
```

After copying the files, every `up` merges the keys umpio sets into the same files and keeps the
rest, so set those keys through umpio ([what `up` writes](../agents.md#what-up-writes)). Keep
the JSON files plain JSON, without comments, because `up` can't merge into a file it can't read,
and warns that the agent is not set up.
