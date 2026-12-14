# Moving an env

`umpio export` writes an env to one file, which holds its config, its workspace and its home.
`umpio import` makes an env from that file, in another install or on another machine. Move an
env this way when it holds more than its remote does: work not yet pushed, an agent's login and
history, or toolchains you'd rather not install again.

## From a source build to the release

A source build ([`umpio-dev`](../install.md)) keeps its envs apart from the release's. To move
one over, export it from the source build and import it into the release:

```console
$ umpio-dev export -e infra
$ umpio import infra.umpio.tar
```

Both commands list what moves, and `import` asks before it makes the env. `umpio up -e infra`
then starts the env and asks for whatever it lacks in this install. The export stops a running
env first, so an env set to pull when it stops
([headless runs](headless.md#the-agents-changes-in-your-folder)) pulls at that point, and the
export exits with 75 when that pull left something out.

A secret that the source build keeps in the keychain (`keyring:umpio-dev/…`) keeps working
until `umpio-dev uninstall` removes it. To keep using it after that, remove the credential from
the env's file (`umpio edit -e infra`), and `umpio up` asks for it again.

## To another machine

Copy the file over and run `umpio import` there (`--name` gives the env another name). An export
with `--no-home` is smaller, but the imported env then installs its agents and toolchains again.

- **Secrets.** The config's refs are read on the new machine, so a keychain entry has to be
  stored there again, an `env:` or `file:` ref needs its variable or file, and
  `[credentials.azure]` needs `az login`.
- **Folders.** An env made from a folder still names that folder as the place `umpio pull`
  writes to. The workspace comes in the file, but sometimes `umpio up` has to fill it again,
  as on a new VM or when the folder was mounted, since the file leaves a mounted folder's files
  out. `umpio up` then copies the folder in only after you say yes.

## What moves

| in the file                                       | not in it                                      |
| ------------------------------------------------- | ---------------------------------------------- |
| the env's file, refs as refs                      | secret values                                  |
| the accepted `umpio.toml`, reviewed again at `up` | the CA, its key and the vault token: made anew |
| your answers about its repos                      | its subnet                                     |
| the workspace, with owners, modes and links       | what `up` rebuilds, and the egress history     |
| the home, unless `--no-home`                      | a mounted folder's files                       |

## Keep the file as a secret

The file holds the env's whole workspace and home. That includes work not yet pushed, files the
sandbox wrote, shell history and agents' logins, and those logins still work from the file.
`export` makes the file readable only by you, and you should delete it once the env is imported.

An archive from someone else holds their env, and its config decides which of your secrets `up`
reads and which hosts get them. Read what `umpio import` lists before you say yes. The rest of
the file is handled as untrusted ([how](../../SECURITY.md#moving-an-env)).
