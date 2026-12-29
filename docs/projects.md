# Projects and repositories

The [README](../README.md) is the overview, and the [guides](guides/README.md) go step by step.

## Team settings: `umpio.toml`

A team commits what the project needs from a sandbox in a `umpio.toml`, so that `umpio init` in
a fresh clone gets the env right:

```toml
# umpio.toml
presets = ["npm", "maven"]
ports = [5173]
sudo = false                     # no root for the env's user, unless a developer's own env says

[[allow]]
host = "api.stripe.com"
note = "payments test API"

[install]
packages = ["libpq-dev"]

[install.tools]                  # a runtime the repo's own files don't pin
java = "21"

[needs]                          # what each developer gives their own env
github = ["acme/web"]            # repos to push to
credentials = ["hetzner"]
sandbox_secrets = ["DATABASE_URL"]
docker = true                    # Docker inside the env, for compose or Testcontainers

[needs.custom.stripe]            # a table names a need and what the team knows of it
host = "api.stripe.com"

[needs.azure]
subscriptions = ["0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0"]

[needs.ca.corp]                  # the CA of the team's internal services
hosts = ["*.corp.example"]
pem = """
-----BEGIN CERTIFICATE-----
…
-----END CERTIFICATE-----
"""
```

A `umpio.toml` can hold the keys that the `umpio.toml` column of [where each key
goes](configuration.md#where-each-key-goes) marks, and the team's remotes
([below](#several-repositories)). It can only ask in `[needs]` for settings that belong to each
developer, such as credentials, secrets, mutes, `[egress]` or `[workspace]`, and for some it
can't ask at all. Its rules and install hosts apply without a question, so they pass stricter
checks than the sandbox's requests and can't use `*`, multi-tenant wildcards, address ranges or
hosts on your network or VPN. The env's own file wins over the `umpio.toml`, which wins over
`config.toml`, and the project's version files win over its `[install.tools]`.

Once a developer has accepted the file, the first `up` asks for whatever `[needs]` names and
the env lacks, with what the team knows already filled in, and writes the answers in the
developer's own env file. For a CA, the question shows its subject, its fingerprint and the
hosts it would cover. Only a developer who accepts the CA trusts it, and only for those hosts.
If a new certificate appears under the same name, umpio asks again. Answering "Later" leaves a
need for the next `up`, and `umpio project needs` asks for them all again.

Anyone who can write to the repository can change this file, code in the sandbox included, so
the file only proposes settings:

- `umpio init` shows the file's settings and asks about them in a separate question, which
  defaults to no. Accepting records that exact text. `--yes` accepts the file and
  `--no-project` leaves it out. An env cloned from a remote reads the file inside the env, so
  its first `up` asks after the clone, and under `--yes` the file waits for
  `umpio project apply`.
- A changed file, whether it came from a `git pull` in the env or from the sandbox itself,
  applies only after you accept the difference. `up` lists the changes and asks. Where it can't
  ask (without a terminal, from the UI, or under `up --all`), the change waits for
  `umpio project apply`. `umpio project ignore` stops applying the file.
- The review spells out write access and uninspected tunnels, while the file's denies can only
  tighten the policy.

`umpio project suggest` drafts a `umpio.toml` from an env that works. The draft starts from the
accepted `umpio.toml` and adds the presets, agents, ports, `[install]`, remote repos, allow
rules (with their notes) and denies from the env's own file. It leaves out, and lists, what
belongs to you or isn't a `umpio.toml`'s to carry: credentials and secrets, mutes, folders on
your machine, the env's `image`, `sudo = false` and drops (the team's file keeps what it has),
expiring grants, and rules the sandbox couldn't ask for. `--write` puts the draft in the env's
folder, and replaces a file already there only with `--overwrite`.

## Folders and remotes

An env's workspace takes one of three forms:

- **A folder, copied.** The first `up` copies the folder into the env, git history included.
  From a git repository it copies only what git doesn't ignore, so `.env`, `*.tfvars` and state
  files stay on your machine, and the copy warns when `.git/config` holds a token. The env works
  on its copy, so your folder changes only through `umpio pull`, or through an unattended pull
  on stop if you turn one on (`umpio pull --on-stop on`).
- **A remote**, with nothing on your machine. With `umpio init acme/web`, the first `up` clones
  the repository into `/workspace` inside the env, through the gate, and nothing from it applies
  or installs until you say yes ([a repository you don't trust](guides/untrusted-repo.md)). The
  UI lists these envs and reviews their `umpio.toml`, but you create them in a terminal.
- **A folder, mounted** (`umpio init --mount`). The env reads and writes the folder itself at
  `/workspace`, `.git` and ignored files included, so there is nothing to pull. What the env
  writes lands on your machine unreviewed, hooks and `.envrc` included, so mount only for an
  env you trust with the folder
  ([the env's own folder, mounted](guides/shares.md#the-envs-own-folder-mounted)).

Work leaves the env as git pushes, which use the repository's credential
([git](configuration.md#git)). `up` asks for the credentials the env's remotes need, and
`umpio repo auth` changes one. `umpio pull` lists the files the env changed since its copy and
writes them once you say yes. If you changed a file too, your version stays unless you pass
`--overwrite`, and a file the env deleted stays as well. Files that tools on your machine act on
by themselves (git metadata, `.envrc` and `.env`, editor and agent settings, CI definitions,
`umpio.toml`; [the full list](../SECURITY.md#filesystem)) are held back unless you pass
`--include-risky`. `umpio pull` never writes outside the folder or through a link, and it skips
`.git` and heavy folders (`node_modules`, `target`, …).

## Several repositories

An env can hold related repositories beside its folder, each at `/workspace/<name>`, so an
agent can work on them together. Each one is either a folder on your machine, copied in and
pulled back to it, or a remote cloned in the env. Commands you run in such a folder on your
machine act on this env. `umpio init --repo`, `umpio repo add|rm|list` or a launchpad's
`umpio.toml` (`[repos.<name>]`, remotes only) sets them up, and `umpio repo auth` sets what the
env may do with each. [Several repositories](guides/multi-repo.md) covers the three ways, their
credentials and a [launchpad example](examples/launchpad/).
