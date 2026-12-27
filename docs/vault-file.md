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
| `beside` | History and open tabs of this computer, encrypted |
| `logs` | [Recordings](/guide/everyday#recordings), if you make any, encrypted |

## Backups

Before the vault changes, Postern keeps a copy of the previous version, at most one per hour. It keeps the last 10, one for each day of the last month, and one for each month of the last year.

**Settings › Vault file › Backups** has a list of them. **Look inside** shows what is in one and is missing now, and then there are two ways back:

- **Bring back what is missing** adds only that. Nothing that you have now changes.
- **Go back to it…** replaces your own connections, credentials and the rest. The state of now becomes a backup first. Shared vaults stay as they are, because they belong to others too.

A backup from before you changed the master password asks for the one from that time.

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
| `format`, `version` | `postern-vault`, `1`. With shared vaults or platforms it is `2`, and Postern 0.1 does not open it. With workspaces, recordings, SSH certificates, the new RDP options (folders, printers, smart cards, microphone, all monitors, no files over the clipboard) or a platform that uses a program it is `3`, which needs 0.4. |
| `id`, `revision`, `savedAt` | Which vault, and which version of it |
| `kdf` | Argon2id with its cost and salt |
| `key` | The data key, encrypted with your master password |
| `payload` | Everything else, encrypted with the data key |

The header is part of what the encryption authenticates, so changing it makes the file fail to open.
