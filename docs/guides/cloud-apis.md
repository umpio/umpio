# Cloud APIs: Hetzner, UpCloud, DigitalOcean, Cloudflare

`[credentials.hetzner]`, `[credentials.upcloud]`, `[credentials.digitalocean]` and
`[credentials.cloudflare]` let each cloud's CLI and its terraform or OpenTofu provider work in
an env while the API token stays outside the sandbox. The env holds a placeholder, and the gate
puts the real token on requests to the cloud's API. [agents.md](../agents.md#cloud-apis) lists
the hosts and variables and what has been verified. Azure is covered in [azure.md](azure.md).

## Set it up

Put the credential in the env's file (`umpio edit`), or once in `config.toml`'s
`[library.<name>]` for the envs that use it
([configuration](../configuration.md#where-each-key-goes)). A team's `umpio.toml` can name
`hetzner` (or another cloud) under `[needs] credentials`, and `up` then asks each developer for
it.

```toml
[credentials.hetzner]
token = "op://Dev/hcloud-web/token"
# write = true            # every method (apply, deploy); without it GET, HEAD and OPTIONS only
```

| cloud | token | where to get one |
| --- | --- | --- |
| `hetzner` | project API token | Hetzner Console > the project > Security > API tokens. Read, unless the env writes |
| `upcloud` | API token (`ucat_…`) | UpCloud Control Panel > Account > API tokens, best under a subaccount with only the permissions the env needs |
| `digitalocean` | personal access token (`dop_v1_…`) | cloud.digitalocean.com/account/api/tokens. Read Only or custom scopes, unless the env writes |
| `cloudflare` | API token | dash.cloudflare.com/profile/api-tokens, or an account token under Manage Account > API Tokens, with only the permissions the env needs |

UpCloud's username and password and Cloudflare's Global API Key aren't supported, so use an API
token, which both clouds recommend.

## Read and write

A cloud credential only reads by default, which means the token goes with GET, HEAD and OPTIONS
and nothing else. Those are what `terraform plan`, `hcloud server list` and
`doctl compute droplet list` send. `write = true` allows every method, as `apply`,
`wrangler deploy` and `hcloud server create` need. Give write only to the envs that apply,
because a server or Worker they create runs outside the sandbox with whatever code in the env
gave it ([why](../../SECURITY.md#cloud-apis)).

The token's permissions are the other limit, and under write they are the only one, so make the
token as narrow as the table above says. UpCloud has no read-only token, so with a credential
that reads, the gate alone keeps an UpCloud token to reads.

Some reads are POSTs and need write, such as Cloudflare's GraphQL Analytics API
(`/client/v4/graphql`).

## Inside the env

The placeholder variable serves as the login, so don't log in inside the env
(`hcloud context create`, `doctl auth init`, `upctl account login`, `wrangler login`). Leave the
token out of the provider block and out of any `.tfvars`, because the provider reads the
variable:

```hcl
terraform {
  required_providers {
    hcloud = { source = "hetznercloud/hcloud" }
  }
}

provider "hcloud" {}   # HCLOUD_TOKEN; likewise upcloud {}, digitalocean {}, cloudflare {}
```

`terraform init` needs the `terraform` (or `opentofu`) preset, which opens the providers'
downloads.

S3-compatible storage (DigitalOcean Spaces, Cloudflare R2, UpCloud Managed Object Storage,
Hetzner Object Storage) signs every request with its keys, which the gate can't add. A terraform
backend there therefore needs its keys in `[sandbox_secrets]`, inside the sandbox.

## Troubleshooting

- **403 from the cloud** (the cloud's JSON error, not the gate's): the token's permissions
  refused the request, as when a Hetzner Read token tries a write (`forbidden`). A 401 means
  the cloud doesn't know the token, because it was revoked or has expired, or because a
  placeholder reached the cloud some other way.
- **`only one authentication method`** from an UpCloud tool: `UPCLOUD_USERNAME` or
  `UPCLOUD_PASSWORD` is set in the env (in `[env]` or a shell profile), so remove it.
- **doctl uses another token**: a context other than `default` is active, and
  `doctl auth switch --context default` switches back.
