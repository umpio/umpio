# Shares

A share keeps a folder up to date in an env as the folder changes. The folder can be on this
machine or in another env. Each change is written inside the receiving env, so file watchers
there (hot reload, test watchers, a notebook's autoreload) pick it up. Nothing the receiving env
writes in the share goes back.

```console
$ umpio share add -e prod pipeline --name code
share code
  from         pipeline
  in the env   /shares/code
  flows        from pipeline to prod; nothing written at /shares goes back
  remove it    umpio share rm -e prod code
```

`umpio share add` puts a folder at `/shares/<name>` in the env named with `-e`. The folder can be
on this machine (`~/Recordings`), another env's whole `/workspace`, or a folder under it
(`pipeline:/workspace/jobs`). The background watcher relays the share while both ends run, and
`umpio status` shows how it is doing.

Files cross as the source saves them, `.git` included. What `.gitignore` leaves out stays
behind, and `--exclude` and `--include` adjust that. An edit that the receiving env makes to its
copy is written over when the source next changes. A share has
[caps](../configuration.md#shares).

## A folder of this machine

Share a folder on this machine for data too large for a repository, such as recordings or
datasets, or for a folder where you drop files for a service in an env:

```console
$ umpio share add -e stt ~/Inbox/audio --name inbox
```

A watcher in the env picks each file up as it lands at `/shares/inbox`. The folder has to be on
a disk (`/Volumes`, `/mnt`, `/media`, `/srv`) or inside your home folder, but never the home
folder itself, a dot-folder, `~/Library` or a key folder (`.ssh`, `.aws`, …). umpio checks the
folder whenever the relay starts, and key folders inside it never cross.

## A folder mounted

`--mount` gives an env the folder itself instead of a copy, for reading and writing:

```console
$ umpio share add -e web ~/dev/site --name site --mount
```

The env gets every file, including `.env`, `.git` and ignored folders, and what it writes lands
here without review. A changed `.git/config`, a hook or an `.envrc` then runs with your next
command here. Mount a folder only into an env you trust with it. If the env only reads the
folder, a relayed share works as well ([mounted folders](../../SECURITY.md#mounted-folders)).

- A file watcher in the env misses edits made here unless it polls.
- Names follow the folder's case rule, so on a Mac's usual disk `Readme.md` in the env is the
  same file as `README.md`.
- On Windows the env can't make a link in the folder or a name that Windows tools can't open
  (`CON`, a trailing dot), and it can't rename a folder that holds a file it has open.

## The env's own folder, mounted

`umpio init --mount` mounts the env's folder at `/workspace` the way a share is mounted, instead
of copying it in:

```console
$ umpio init ~/dev/site --mount
```

With the folder mounted, there is nothing to pull. A repo that `umpio repo add` clones lands in
the folder here. To put another folder of yours beside it, make that folder a separate share
(`umpio share add --mount`) rather than a repo. To mount the folder of an env that copies it,
run `umpio pull`, then `umpio rm` the env, and run `umpio init --mount` again.

## Code an agent writes, run against data it must not see

The agent works in one env against fake data, while another env with no agent holds the data's
credential and runs the code. Production rows stay in the second env.

```console
$ umpio init ~/dev/pipeline --agent claude
$ umpio init --virtual --name prod
$ umpio share add -e prod pipeline --name code
$ umpio var set -e prod PYTHONPATH=/shares/code/src
```

Give `prod` the data's credential as one that the gate adds, so the code there can use it but
never read it, and allow egress to that service only. For Databricks Connect, whose gRPC the
gate reads, the credential looks like this:

```toml
# prod's env file
[credentials.custom.databricks]
host = "adb-1234.5.azuredatabricks.net"
secret = "op://Private/databricks-prod/token"
write = true
paths = ["/spark.connect.SparkConnectService/*"]
placeholder_env = { DATABRICKS_TOKEN = "placeholder" }
```

Open `prod` in your editor (`umpio open -e prod`) and keep the notebook in its `/workspace`,
never in `/shares/code`. With `%load_ext autoreload` and `%autoreload 2`, each cell runs what
the agent last saved, in the same Spark session. Give the agent schemas or a made-up sample,
never rows.

In `prod`, the agent's code can do whatever the credential allows, writes included, so keep the
credential to the least the code needs. Jobs and UDFs on the cluster run outside the gate, and
what you paste from `prod` into the agent's chat reaches its model.
