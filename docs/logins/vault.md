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

## SSH certificates

The SSH engine of Vault signs keys for a short time. Then no key has to lie on any server, and nothing is left when somebody leaves.

As the path of a connection or a folder, enter `ssh-sign:mount/role/user`, for example `ssh-sign:ssh/admins/anna`. For each connection, Postern makes a new key, lets Vault sign it for that user, and forgets both afterwards.

In Vault, this needs a role for user certificates:

```bash
vault secrets enable ssh
vault write ssh/config/ca generate_signing_key=true
vault write ssh/roles/admins - <<'JSON'
{
  "key_type": "ca",
  "allow_user_certificates": true,
  "allowed_users": "anna,ben",
  "default_extensions": { "permit-pty": "" },
  "ttl": "10m"
}
JSON
```

and a policy that allows signing:

```hcl
path "ssh/sign/admins" {
  capabilities = ["update"]
}
```

On the servers, `TrustedUserCAKeys` in `sshd_config` names a file with the public key of the engine, which `vault read -field=public_key ssh/config/ca` shows.

`permit-pty` is needed for a terminal, and `permit-port-forwarding` for jump hosts and tunnels.

## Not supported yet

Other dynamic secrets, such as database accounts.
