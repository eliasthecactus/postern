# Security

What Postern protects, how, and where that ends. If you find a hole, please [report it privately](https://github.com/eliasthecactus/postern/security/advisories/new).

## The vault

There is no unencrypted mode, and no default password.

| | |
|---|---|
| Your master password becomes a key with | Argon2id, 128 MiB of memory, 3 passes |
| That key protects | A random 256-bit key |
| Which encrypts everything with | XChaCha20-Poly1305 |

Someone who gets the file learns its size, when it was saved, and nothing of what is in it, not even the names of your servers. Someone who changes it, including the part that is readable, makes it fail to open.

Changing the master password creates a new key and encrypts everything again. Old backups still open with the old password.

## In the app

- **The interface never gets your secrets.** It learns that a password is set, not what it is, unless you ask to see it.
- **Locking** happens after 15 minutes, when you want, and wipes the key. Open sessions go on, but take no input and give out nothing that is stored.
- **Copied passwords** leave the clipboard after 30 seconds, and are never offered to a remote desktop.
- **Pasted text** loses its control characters, so nothing hidden in it can run by itself.
- **Programs** in a connection start only after you agreed to that exact command.

### Unlock with this device

Puts the vault's key into the keychain of your system. It is convenient, and it means that whoever can use your account on this computer can open the vault. It is off until you turn it on.

## On the way to a server

- **SSH**: Postern remembers the key of each server. A new one has to be confirmed, a changed one stops the connection with a warning.
- **RDP**: always inside TLS. The certificate has to be valid for your computer, or be confirmed once.
- **VNC**: depends on the server, see [VNC](/connect/vnc#how-secure-is-it). Once a server has shown a certificate, nothing less is accepted from it.
- **PAM systems**: HTTPS with a valid certificate, without exceptions and without following redirects.
- **Telnet** has no protection at all.

Questions that come from a server are marked as such.

## Shared vaults

Entries that you [share](/share/) are encrypted before they leave your computer. The server passes them on and can neither read them nor let anyone in, because every app checks an owner's signature for that. It does see the names of members and when something changes. [What the server can see](/share/server#what-the-server-can-see), and [how it works](/develop/sharing).

- **Everyone in a shared vault can find out its passwords**, whatever their role. Personal logins and PAM accounts stay personal.
- **Someone who is removed** gets nothing new. What they knew, they still know, so change those passwords.
- **Someone who may edit** can change where a shared connection leads. Before your own login or PAM account goes to a new place, and before a command, a tunnel or a program starts, Postern asks you.

## Updates

An update has to be signed with a key that is not part of the download, or the app refuses it. All files are built on GitHub from the public source, with a [statement you can check](/guide/install#check-a-download).

## Where it ends

Postern cannot protect you from:

- **Someone in control of your computer** while the vault is open. A program with your rights can read the memory of others.
- **A weak master password.** It can be tried as often as somebody likes, once they have the file.
- **A server you signed in to.** It gets the password, and with agent forwarding it can use your keys.
- **Someone you share a password with.** Whoever can use it can also read it.
- **Session logs**, which are plain text files.

## Privacy

Postern sends no statistics and has no account. The only request it makes by itself asks GitHub for the newest version, and you can turn that off. If you use a shared vault, it also talks to the server that you or your team chose.

## Reviews

Before the first release, a separate review of the code looked for ways to attack it. It was done with an AI model, not by a security company. It found 18 problems, some of them serious. All of them were fixed before the release, and most of the attacks that worked are now [automatic tests](https://github.com/eliasthecactus/postern/blob/main/crates/core/tests/attacks.rs).

Shared vaults, their server and the platforms were reviewed the same way before they were released. Two reviews found 30 problems, among them ways to lose changes after a restored backup and to lead somebody's own login to another server. They were fixed before the release, and what does not go away is listed above and in the [limits of the design](/develop/sharing#limits-of-the-design).

No independent person has audited Postern so far.
