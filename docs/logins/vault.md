# HashiCorp Vault and OpenBao

Under **Settings › PAM and passwords**, add **HashiCorp Vault / OpenBao**.

| Field | Value |
|---|---|
| Address | `https://vault.example.com:8200` |
| Sign in with | **Token**, **User name and password**, **LDAP** or **AppRole** |
| Mount of the key/value engine | Usually `secret` or `kv` |
| Namespace | For Vault Enterprise and HCP |

On a connection, enter the **path** below the mount, for example `servers/web01`, or search for it. Version 1 and version 2 of the key/value engine both work.

## What a secret looks like

```bash
vault kv put -mount=secret servers/web01 username=ops password=…
vault kv put -mount=secret servers/web02 username=ops private_key=@id_ed25519
```

Postern knows the names `username`, `password`, `domain`, `private_key`, `passphrase` and `totp`.

## A policy that is enough

```hcl
path "secret/data/servers/*" {
  capabilities = ["read"]
}
path "secret/metadata/*" {
  capabilities = ["list"]
}
```

The second part is for the search only.

## Not supported yet

Dynamic secrets, such as signed SSH certificates or database accounts.
