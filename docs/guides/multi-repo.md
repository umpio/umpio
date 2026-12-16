# Several repositories in one env

An env's folder can have related repositories beside it, each at `/workspace/<name>` in the
env, so an agent can read them together and change them in one session. You can set them up
from the command line, from a file the team commits, or both.

## From the command line

```console
$ umpio init ~/dev/platform --repo ~/dev/api --repo acme/web
$ umpio repo add https://dev.azure.com/fabrikam/Infra/_git/infra --name infra --branch main
```

A host folder is copied in on the first `up` and pulled back to that folder, while a remote is
cloned inside the env through the gate. The env's file keeps both as `[workspace.repos.<name>]`
([configuration](../configuration.md)).

## A virtual workspace

An env doesn't need a folder of its own. `--virtual` makes an env whose `/workspace` holds only
its repos, side by side, and creates nothing on your machine:

```console
$ umpio init --virtual --name platform --repo ~/dev/api --repo acme/web
```

![A virtual workspace of two repos, opened in a terminal workspace where Claude Code adds a route](../casts/virtual-workspace.gif)

`/workspace` itself is never pulled, so keep work inside a repo's folder. The env's own file is
its only config, because a virtual workspace has no `umpio.toml`. When the folder you give
`umpio init --repo` is itself a git repository, init asks whether the repos go side by side, in
a virtual workspace that holds the folder as one of them, or inside it. On an env that exists,
the first `umpio repo add` won't nest a repo inside such a folder and gives the `--virtual`
command instead.

## From a launchpad

A launchpad is a repository that holds a `umpio.toml` listing the remotes, and usually a
`mise.toml` with the toolchains of every repo under it
([examples/launchpad](../examples/launchpad/)). Every developer who clones it and runs
`umpio init` gets the same env:

```console
$ git clone https://github.com/acme/platform && cd platform && umpio init
```

If you'd rather have nothing on your machine, `umpio init acme/platform` clones the launchpad
inside the env, and then its repos once you accept its `umpio.toml` there
([untrusted-repo.md](untrusted-repo.md)). [Team settings](../projects.md#team-settings-umpiotoml)
lists what else the file may hold.

## Both

A local checkout replaces the launchpad's clone of the same name:

```console
$ umpio init --repo ~/dev/api
```

## Credentials

For each repo that no credential covers, `umpio up` and `umpio repo add` ask what the env may do
with it: fetch it if it is public, read it with a token, or read and push with a token.
`umpio repo auth <repo>` asks again.

- **GitHub.** A token reaches one owner's repos, so each owner gets a `[[credentials.github]]`.
  A classic token that reaches several owners can be one credential for all of them, and then
  `gh pr create` reaches every repo.
- **Azure DevOps.** One `[credentials.azure_devops]` covers them, because its PAT reaches the
  repos of several organizations.
- **Any other forge** (GitLab, Forgejo, Gitea, Bitbucket) gets a `[[credentials.git]]` per host.

Their keys, SSH remotes and pull requests are covered under [git](../configuration.md#git).

## Moving files

Work leaves the env by `git push`, or through `umpio pull`, which writes each repo copied from a
host folder back to that folder ([pulls](../projects.md#folders-and-remotes)). A cloned repo
comes back only with `umpio pull --repo <name>`, and it lands in the env's folder. Inside the
env, the repos are listed in the folder's `.git/info/exclude`, so a launchpad's `git status`
stays clean.
