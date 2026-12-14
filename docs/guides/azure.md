# Azure

`[credentials.azure]` lets `az`, terraform's azurerm provider and the Azure SDKs in an env work
on the subscriptions you list while the tokens stay outside the sandbox. To these tools, the env
looks like an Azure VM with a managed identity ([how](../../SECURITY.md#azure)). Hetzner,
UpCloud, DigitalOcean and Cloudflare are covered in [Cloud APIs](cloud-apis.md).

## Set it up

Put the credential in the env's file (`umpio edit`), so that each env names what it reaches. A
team's `umpio.toml` can ask for it with `[needs.azure]`
([team settings](../projects.md#team-settings-umpiotoml)).

### With your own `az` login

By default, tokens come from the Azure CLI on your machine, signed in as you. Run `az login`
there first (`az login --tenant <tenant>` for another tenant). The env works as long as that
login does.

```toml
[credentials.azure]
subscriptions = ["0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0"]
access = "read"                       # the default
# tenant = "contoso.onmicrosoft.com"  # another tenant than az's current one
```

### With a service principal

A service principal suits an env that writes, or one that should not act as you. Create one on
your machine with only the role it needs:

```console
$ az ad sp create-for-rbac --name umpio-web --role Contributor \
    --scopes /subscriptions/<id>/resourceGroups/web-dev
```

Keep its `password` in a secret store and refer to it in the credential:

```toml
[credentials.azure]
subscriptions = ["0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0"]
access = "write"
tenant = "<tenant from the output>"
client_id = "<appId from the output>"
client_secret = "op://Dev/azure-umpio-web/password"
```

Contributor, the usual role, can still give anyone the secrets of a key vault that uses access
policies, because it can write the vault itself. Scope the role to the resource groups the env
works on.

### Data planes

Resource Manager is always reachable. Key Vault, Storage and Microsoft Graph take tokens of
their own, so name what the env may reach:

```toml
key_vaults = ["kv-web-dev"]           # kv-web-dev.vault.azure.net
storage_accounts = ["webdevstate"]    # its blob, queue, table, file and dfs hosts
graph = true                          # graph.microsoft.com, read-only
```

## Read and write

With read access, the token goes only with GET, HEAD and OPTIONS, which leaves most tools able
only to plan. Some reads at Azure are POSTs and need write, such as a storage account's keys
(`listKeys`, which terraform calls when it refreshes a storage account) and Key Vault's
`decrypt` and `sign`. Write lets code in the env do whatever the identity's roles allow on the
listed subscriptions, so the role is the real limit. The [Azure](../configuration.md#azure)
reference lists each host and method.

Under write, the gate still refuses two kinds of request, whatever rule allows them:

- **What gives access** is refused at every scope: role assignments and definitions, PIM,
  federated identity credentials, Lighthouse delegations, key vault access policies and
  `elevateAccess`. Each of these can give someone outside the env lasting access.
  `role_assignments = true` allows them, for terraform that manages roles.
- **Deployments**, deployment scripts and stacks are refused because they run with all of the
  identity's roles, beyond the listed subscriptions, and can assign roles.
  `deployments = true` allows them.

Microsoft Graph gets its token on reads only.

## Inside the env

When the image has `az`, `up` logs it in (`az login --identity`, then `az account set` to the
first subscription), so `az group list` just works. Never run `az login` inside the env, because
the gate is the identity.

Terraform's azurerm provider reads `ARM_USE_MSI=true`, `ARM_SUBSCRIPTION_ID` and
`ARM_TENANT_ID`, and the env sets all three. `ARM_TENANT_ID` comes from `tenant`, or else from
the tenant of your `az` login's token:

```hcl
provider "azurerm" {
  features {}
  # With access = "read", don't register resource providers on plan:
  resource_provider_registrations = "none"   # azurerm 4; 3.x: skip_provider_registration = true
  storage_use_azuread = true                  # storage data through its token, not account keys
}

terraform {
  backend "azurerm" {
    use_msi          = true
    use_azuread_auth = true   # list the state's account under storage_accounts
    # storage_account_name, container_name, key, resource_group_name as usual
  }
}
```

The SDKs' `DefaultAzureCredential` and `ManagedIdentityCredential` find the managed identity on
their own, and `AZURE_SUBSCRIPTION_ID` holds the first subscription.

A token that code in the env gets (from `az account get-access-token`, the SDKs or IMDS) is a
placeholder. It carries the real token's header and the claims tools read (audience, issuer,
times, tenant, object and application IDs, subject, identity type, version), with a signature
that can't verify. Tools that read the claims, such as terraform's `azurerm_client_config`, get
true values. Names, addresses, roles and scopes stay out, and the token itself works nowhere.

## Troubleshooting

- **401 from Azure after the laptop slept**: the token expired while the background watcher
  wasn't running. The token is read again within a minute, and `umpio vault reload` reads it at
  once.
- **403 with `AuthorizationFailed`** in Azure's JSON body: Azure's RBAC refused the identity,
  not the gate. Give the identity a role on that scope.
- **403 from the gate** (`x-proxy-error: blocked-by-umpio`) at another vault or storage
  account: name it in `key_vaults` or `storage_accounts`. The `umpio allow` command that the 403
  suggests would send no token.
- **`az login --identity` failed** at `up`: `umpio egress -e <env> --denied --since 10m` shows
  what the login was refused, and `umpio up` tries again.
- umpio supports only Azure's public cloud. Sovereign clouds (Azure Government, Azure China)
  aren't supported.
