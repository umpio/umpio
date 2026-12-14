# Private package feeds

Packages from a private feed install in an env with your token, which the gate adds on the way
out, so code in the env never gets it. umpio supports feeds on Azure DevOps, GitHub Packages,
and self-hosted Gitea, Forgejo and GitLab.

## Add a feed

```sh
umpio feed add https://pkgs.dev.azure.com/acme/web/_packaging/packages/pypi/simple/
umpio feed add @acme:registry=https://npm.pkg.github.com
umpio feed add https://git.acme.internal/api/packages/acme/pypi/simple
umpio feed add https://gitlab.acme.internal/api/v4/projects/12/packages/npm/
```

Give the feed's URL as the project's settings have it, in `pip.conf`, a uv index, `.npmrc`,
`nuget.config`, or a Maven or cargo registry. `feed add` asks for the token and says what the
token reaches. A shell opened before the env's first feed needs a restart.

Each service needs the token below, which goes on installs only (GET and HEAD):

| Service         | Token                                                       |
| --------------- | ----------------------------------------------------------- |
| Azure DevOps    | a PAT with **Packaging (Read)**                             |
| GitHub Packages | a classic token with **read:packages**                      |
| Gitea, Forgejo  | a token with **read:package**                               |
| GitLab          | a personal, group or project access token with **read_api** |

## Azure DevOps

```toml
[credentials.azure_devops]
token = "op://Dev/ado-feeds/token"
feeds = ["acme/web/packages"]       # `acme/packages` for a feed of the organization
```

The PAT goes on every feed of the feed's organization, on `pkgs.dev.azure.com` and
`<org>.pkgs.visualstudio.com`, because a feed's index links its files by ID rather than by name.
Stored packages download from Azure Storage at a signed URL
([storage redirects](../../SECURITY.md#storage-redirects)).

A feed with upstream sources (PyPI, npm, NuGet, Maven, crates.io) saves a package into the feed
on its first install, which needs the **Feed and Upstream Reader (Collaborator)** role. With
only Reader, that install fails with 401 or 403, outside an env as well.

## GitHub Packages

```toml
[[credentials.github]]
token = "op://Dev/gh-packages/token"
feeds = ["acme"]                    # owners
```

GitHub's package registries take only a classic token (or `gh auth token`), so feeds get a
`[[credentials.github]]` of their own beside the one for repos. That entry's token goes on the
owners' paths of the npm, Maven, NuGet and RubyGems registries. Downloads redirect to one host
per registry: `pkg-npm.githubusercontent.com`, `github-registry-files.githubusercontent.com`,
and two on Azure Storage for NuGet and RubyGems.

## Gitea and Forgejo

```toml
[[credentials.git]]
host = "git.acme.internal"
token = "op://Dev/gitea-packages/token"
feeds = ["/api/packages/acme"]
```

A feed belongs to an owner, and the token goes on that owner's path, for every package type, as
`Authorization: Bearer`.

## GitLab

```toml
[[credentials.git]]
host = "gitlab.acme.internal"
token = "op://Dev/gitlab-packages/token"
feeds = ["/api/v4/projects/12", "/api/v4/groups/7"]
```

Name a project's feed by the project's numeric ID, which the project's page shows under its
name. A group's endpoint (`/api/v4/groups/7/-/packages/`) and the instance's
(`/api/v4/packages/`) link their files to each project's packages path, so a token on either
reaches the packages of every project the token can read. The token goes as
`Authorization: Bearer`, which GitLab's npm endpoints require. A personal, group or project
access token works, but a deploy token doesn't.

## On a company network

For a self-hosted instance on a private network, `umpio feed add` sets `private = true`. For one
whose certificate an internal CA signed, `--ca <file>` names that CA.

An instance whose object storage redirects downloads (GitLab without proxied downloads, Gitea
with direct serving) sends them to its storage host, and `umpio egress` then shows that host
refused. Name the host exactly:

```console
$ umpio feed add <feed URL> --storage-host minio.acme.internal
```

The env then reaches only the URLs a feed sent it to. Don't allow the storage host with a rule,
because that opens every object on it. Never name a public registry (`registry.npmjs.org`,
`pypi.org`) as a storage host. GitLab redirects a package it lacks to a public registry, so the
env would pick the URL.

## In the project

The project's settings keep the feed's URL and no credential. Where a client sends nothing
without a login, the env gives it a placeholder, which the gate replaces:

- uv with `authenticate = "always"` on the index finds a netrc login, and so do pip and poetry.
  A keyring setup (`VssSessionToken@` in the URL) needs no keyring in the env.
- For a registry that requires authentication, cargo gets a token from a credential provider
  that the env sets up. A real token in `CARGO_REGISTRIES_<NAME>_TOKEN` or `credentials.toml`
  takes precedence.
- npm needs nothing, because an `.npmrc` that reads its token or password from a variable works
  with the variable unset.

## When it fails

- A 401 from the feed means the token lacks the scope above, has expired, or belongs to another
  account. `umpio vault status` shows whether the vault holds it.
- When a self-hosted host times out, either `private = true` is missing or the network or VPN
  that reaches it is down on this machine. A certificate error means `ca` is missing or names
  another CA.
