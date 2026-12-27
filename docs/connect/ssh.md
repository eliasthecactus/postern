# SSH

Terminal sessions with tabs, splits, search, links and copy on select. Several tabs to the same server share one connection, so a second one opens without signing in again.

## Signing in

Postern tries what the login has, in this order: the private key, the SSH agent, the password, and then the questions the server asks. If a server wants a password *and* a code, it gets both.

- **Private keys** in OpenSSH, PEM and PuTTY format, with or without a passphrase. Paste one, or choose a file. The key is stored in the vault, and the file is no longer needed.
- **New keys**: **Settings › Credentials › Create SSH key** makes an Ed25519 key. Copy its public half from there and add it to `~/.ssh/authorized_keys` on the server.
- **SSH agent**: on Windows, the OpenSSH agent and Pageant.
- **YubiKeys and other security keys**: see [below](#yubikeys).
- **Certificates**: see [below](#certificates).
- **One-time codes**: with the TOTP seed in the login, Postern answers the question for a code. Your vault then holds both factors, which is convenient and weaker than a separate device.

When a server asks something itself, the dialog says so: "web-01 asks". Your master password is never the answer to that.

## YubiKeys

A key on a YubiKey never leaves it, so Postern asks the SSH agent of your computer, and the agent asks the YubiKey. Turn on **Offer the keys of the SSH agent** in the login. When the YubiKey blinks, touch it.

| Kind of key | How it gets into the agent |
|---|---|
| FIDO2 (`ed25519-sk`, `ecdsa-sk`) | `ssh-add ~/.ssh/id_ed25519_sk` |
| PIV | `ssh-add -s` with the path of Yubico's library `libykcs11` |
| OpenPGP | `gpg-agent` with SSH support takes the place of the SSH agent |

- Postern uses the agent that `SSH_AUTH_SOCK` names, on Windows the OpenSSH agent or Pageant. Programs that start from the Dock do not see what your shell sets, so on macOS a second agent has to be made known with `launchctl setenv SSH_AUTH_SOCK …`, and Postern started again.
- The SSH that comes with macOS cannot use FIDO2 keys on its own. The one from Homebrew can, with its own `ssh-agent`.
- The file `id_ed25519_sk` only points to the YubiKey. Pasting it as a private key does not work.
- Codes from a YubiKey go into the dialog when the server asks for one.

A remote desktop can use a YubiKey as a [smart card](/connect/rdp), in the built-in client on Windows only. The vault itself cannot be opened with a YubiKey.

## Certificates

If your company signs SSH keys instead of copying them to every server, there are two ways:

- **A certificate you already have.** Paste it below the private key, or choose the key file: Postern takes the `-cert.pub` next to it along. The form says who it is for and until when.
- **A new one for every connection**, signed by [HashiCorp Vault or OpenBao](/logins/vault#ssh-certificates). Nothing has to be stored for that.

The servers can have certificates too. Then nobody has to confirm the key of each one:

1. Open **Settings › Known hosts › Trust an authority**.
2. Enter the hosts it speaks for, such as `*.example.com`, and its public key.

A server that shows a valid certificate of that authority is trusted without a question. One without a certificate is asked about as before.

## Copy and paste

- Pasting several lines asks first, because a line break runs a command. Turn that off under **Settings › Sessions**.
- **Files** can be pasted and dropped into a terminal. On a server, Postern offers to upload them. A local shell gets their paths.
- **Copy as soon as text is selected** is a switch under **Settings › Sessions**.

## Options

| Option | What it does |
|---|---|
| Run after connecting | For example `tmux new -As main` |
| Keep alive every | Seconds between small signals, so that firewalls do not cut quiet sessions |
| Forward the SSH agent | Lets the server use your keys while you are connected, and its administrators too. A [jump host](/connect/routes#jump-hosts) is the safer way to reach the next server. |
| Compress | For slow links |
| Allow outdated algorithms | SHA-1 and CBC, for equipment that knows nothing newer. Set it on that one device, not on a folder. |

## Broken connections

When the network drops, Postern tries again up to five times, with growing pauses. It never repeats a login that was refused, so it does not lock your account.

What ran on the server is gone, unless it ran in `tmux` or `screen`. Set `tmux new -As main` under **Run after connecting** and you are back where you were.
