# 1Password and Bitwarden

Postern uses the official command-line tools, so it needs them installed. Your items stay where they are.

## 1Password

1. Install the [1Password CLI](https://developer.1password.com/docs/cli/get-started/).
2. In the 1Password app, turn on **Settings › Developer › Integrate with 1Password CLI**.
3. In Postern, under **Settings › PAM and passwords**, add **1Password**. With more than one account, enter the address of the right one.

1Password asks for your fingerprint or password when Postern needs a login. On a computer without the app, use a **service account token** instead.

## Bitwarden

Also works with Vaultwarden.

1. Install the [Bitwarden CLI](https://bitwarden.com/help/cli/) and sign in once:

   ```bash
   bw login
   ```

2. In Postern, add **Bitwarden**. Leave the master password empty to be asked once per unlock.

The CLI works with its own copy of your vault. After a change elsewhere, run `bw sync`.

## What is used

User name, password, one-time code, and a private key if the item has one.
