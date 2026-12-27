# The vault file

Everything is in one encrypted file. **Settings › Vault file** shows where, and opens or creates another one.

## Where things are

| System | Folder |
|---|---|
| Windows | `%APPDATA%\io.github.eliasthecactus.postern` |
| macOS | `~/Library/Application Support/io.github.eliasthecactus.postern` |
| Linux | `~/.local/share/io.github.eliasthecactus.postern` |

| Name | What it is |
|---|---|
| `vault.postern` | The vault |
| `vault-backups` | Older versions of it |
| `settings.json` | Appearance and behaviour. No secrets, except a key for [Touch ID or Windows Hello](/security#touch-id-and-windows-hello), which only this computer can use. |
| `logs` | Session logs, if you record any |

## Backups

Before saving, Postern keeps a copy of the previous version, at most one per hour, and the newest 20 of them. To go back to one, open it under **Settings › Vault file**.

They are next to the vault, so they do not help when the disk fails. Include the folder in your normal backup.

## On several computers

Put the vault into a folder that your computers share: a network drive, Syncthing, Nextcloud, OneDrive, iCloud Drive or Dropbox. The service sees only the encrypted file.

- Changes from another computer appear by themselves after a few seconds.
- If two computers change different things, both changes survive, as long as the file had time to arrive.
- If both save at the same moment without a connection, your sync service keeps two files. Open the second one and copy over what is missing.

This is for the computers of one person. For several people there are [shared vaults](/share/), where everyone has a password, a role and logins of their own.

## Format

A JSON file with a readable header and an encrypted body.

| Field | Content |
|---|---|
| `format`, `version` | `postern-vault`, `1`. With shared vaults or platforms it is `2`, and Postern 0.1 does not open it. |
| `id`, `revision`, `savedAt` | Which vault, and which version of it |
| `kdf` | Argon2id with its cost and salt |
| `key` | The data key, encrypted with your master password |
| `payload` | Everything else, encrypted with the data key |

The header is part of what the encryption authenticates, so changing it makes the file fail to open.
