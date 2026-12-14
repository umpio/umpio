# A repository you don't trust

`umpio init <remote>` makes an env whose workspace is cloned inside the env, through the gate.
Nothing from the repository lands on your machine. Nothing it wrote runs or installs, and
nothing it asks for is granted, until you say yes. Use it to try a project you found, to review
a contributor's branch, or to work on a repository you haven't cloned.

```console
$ umpio init acme/web
```

`umpio init` takes `owner/repo` on GitHub or any git URL ([commands](../commands.md)), and
`--branch` picks a branch. A path such as `./acme/web` is a folder, not a remote. `--no-sudo`
leaves the env's user no way to become root, so what the repository runs can't change the
system ([sudo](../configuration.md#sudo)).

## The first `up`

`umpio up -e web`, which `init` runs, goes through these steps in order:

1. **Access to the remote.** umpio asks about it before the gate starts. Pressing Enter treats
   the repository as public. A private repository needs a token that can read it, and "Read and
   push" lets the env push branches. "Later" clones nothing for now, and
   `umpio repo auth -e web acme/web` asks again.
2. **The clone.** The env's user clones the repository once the self-test has passed
   ([what it leaves out](../../SECURITY.md#repositories-cloned-inside)).
3. **The clone's `umpio.toml`.** umpio shows the file in full, so read what it lets past the
   gate. Enter leaves it out, and `umpio project apply -e web` applies it later.
4. **What the clone suggests.** umpio offers presets for the registries the clone's files use,
   then the clone's installs. mise installs what the clone's files pin, and a `mise.toml` can
   run commands in the env. Until you say yes, each `umpio up -e web` asks again.

`umpio init acme/web --yes` asks nothing. It treats the remote as public and runs the installs,
and the clone's `umpio.toml` waits for `umpio project apply`.

## Working in the env

The env has no folder on your machine, so commands take `-e web`, as in `umpio shell -e web` or
`umpio agent run -e web claude`. A shell, an editor or an agent starts mise in `/workspace`, and
the clone's `mise.toml` can run commands there, inside the sandbox.

To push from the env, answer "Read and push" in `umpio repo auth -e web acme/web`. To copy the
env's files to your machine, pull them into a new or empty folder:

```console
$ umpio pull -e web --to ~/review/web
```

You review the pull like any other ([what it holds back](../projects.md#folders-and-remotes)).
On a new VM the env starts empty, and its next `up` clones the repository again.
