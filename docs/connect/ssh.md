# SSH

Terminal sessions with tabs, splits, search, links and copy on select. Several tabs to the same server share one connection, so a second one opens without signing in again.

## Signing in

Postern tries what the login has, in this order: the private key, the SSH agent, the password, and then the questions the server asks. If a server wants a password *and* a code, it gets both.

- **Private keys** in OpenSSH, PEM and PuTTY format, with or without a passphrase. Paste one, or choose a file. The key is stored in the vault, and the file is no longer needed.
- **New keys**: **Settings › Credentials › Create SSH key** makes an Ed25519 key. Copy its public half from there and add it to `~/.ssh/authorized_keys` on the server.
- **SSH agent**: on Windows, the OpenSSH agent and Pageant.
- **One-time codes**: with the TOTP seed in the login, Postern answers the question for a code. Your vault then holds both factors, which is convenient and weaker than a separate device.

When a server asks something itself, the dialog says so: "web-01 asks". Your master password is never the answer to that.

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
