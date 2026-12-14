# Agent settings

This guide covers an agent's model, effort and arguments, a credential given without the
questions, and commits without AI attribution. Your settings for an agent, such as its theme and
instructions, are in [your settings in every env](your-settings.md). Running an agent on a model
server instead of the cloud is in [model servers](model-servers.md), and
[agents.md](../agents.md) lists what each agent takes.

## Model and effort

You can set the model and effort per env in the env's file, for a team in `umpio.toml`, or in
`config.toml` for every env that has the agent. Where more than one sets them, the closest wins:

```toml
[agents.claude]
model = "opus"        # an alias or a model name
effort = "medium"     # each agent's values: agents.md
```

`up` writes them into the agent's settings, so `/model` or `/effort` in a session still changes
them until the next `up`.

## Arguments

Arguments go in the same places as `model`:

```toml
[agents.claude]
args = ["--tools", "Bash,Read,Edit"]   # every start through umpio: `agent run`, `umpio run`
headless_args = ["--bare"]             # `umpio run` only, after `args`
```

`args` and `headless_args` follow the agent's command, and `umpio agent run claude -- …` adds
more for one start. Typing `claude` in a shell starts the agent without them. Claude Code's
`--bare` needs an `api_key` or a model server ([agents.md](../agents.md#claude-code)).

A team's `umpio.toml` may set arguments, but only you can set the flags that turn off or loosen
the agent's permission prompts.

## Credentials without the prompt

Scripts and setups without a terminal give the credential on the command line:

```console
$ umpio agent add claude --credential oauth_token=op://Private/claude/token
$ umpio init --agent claude --credential oauth_token=op://Private/claude/token
```

`--credential` replaces the provider's credential and keeps its other settings
(`server_tools`, `write`). Each command's `--help` lists the forms it takes.

## Commits without AI attribution

Claude Code adds a `Co-Authored-By` trailer to commits and a "Generated with Claude Code" line
to pull requests. `attribution` in its settings turns both off, but only by changing what Claude
is told, so a model can still write them. A `PreToolUse` hook enforces the setting by refusing
such a commit or pull request, and Claude writes it again. The setting and the hook go in
`~/.config/umpio/home/.claude/`:

```json
{
  "attribution": { "commit": "", "pr": "" },
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "sh \"$HOME/.claude/hooks/no-ai-attribution.sh\""
          }
        ]
      }
    ]
  }
}
```

The hook runs `hooks/no-ai-attribution.sh` from the same folder:

```sh
#!/bin/sh
# Refuse a commit or pull request that carries AI attribution; exit 2 tells Claude why.
input=$(cat)
case $input in
  *"git commit"* | *"gh pr create"* | *"gh pr edit"* | *"/pulls"*) ;;
  *) exit 0 ;;
esac
if printf "%s" "$input" |
  grep -qiE "co-authored-by:[^\"]*(claude|anthropic|noreply@openai)|generated with \[?(claude|codex)"; then
  echo "Leave out AI attribution: no Co-Authored-By trailer for an AI and no \"Generated with\" line." >&2
  exit 2
fi
```

A line in `CLAUDE.md` beside them says the same, so Claude rarely needs the hook. A commit
message read from a file (`git commit -F`) passes the hook unchecked.
