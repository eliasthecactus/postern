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
- **Locking** happens after 15 minutes, when you want, and wipes the key. Open sessions go on, but take no input and give out nothing that is stored. They belong to the locked vault: when another one is opened, they end. The same happens when the master password was changed on another computer in the meantime. [Without a vault](/guide/everyday#without-a-vault) there is no password, and so no lock.
- **Copied passwords** leave the clipboard after 30 seconds, and are never offered to a remote desktop.
- **Pasted text** loses its control characters, so nothing hidden in it can run by itself.
- **Programs** in a connection start only after you agreed to that exact command. The same goes for a program that you enter for a platform, and for your own editor.
- **History, open tabs and recordings** are in files of their own, encrypted with a key that is in the vault. A session can go on recording while Postern is locked, but older recordings stay closed.
- **What you delete** stays in the vault for 30 days, encrypted. **Empty the trash** removes it at once, but not from the [backups](/vault-file#backups).

## Without the master password

Off until you choose something else under **Settings › Security › Open the vault with**. The master password always works too.

### Touch ID and Windows Hello

The key of the vault is encrypted for the security chip of this computer, which gives it back only after its own check of you. Without that check, the file is of no use to anybody, and neither is it on another computer.

- **Touch ID** needs your finger. The password of the Mac is not enough. When fingerprints are added or removed, the chip refuses for good, and you need the master password once.
- **Windows Hello** also accepts its PIN. On a computer without a security chip (TPM), Windows protects the key with software only.
- **Linux** has no common way to do this, so it is not offered there.

The question comes from your system, and any program can make your system ask. Give your finger only when you wanted to unlock.

### This computer, without asking

Puts the key into the keychain of your system. It is convenient, and it means that whoever can use your account on this computer can open the vault.

## Passwords for sudo

Postern sees that `sudo` asks because the server prints the question. A server can print anything, also a fake question. So Postern offers to type the password and waits for you.

**Type it right away** does not wait. Then a server that somebody took over can get the password of your login without your help, at the latest after your next command. It does get that password anyway when you sign in with it, but not when you use a key. The same goes for a server you reach from there with `ssh`, if your name is the same on it.

To limit the damage, Postern types it only within 15 seconds after you pressed Enter, only when the question contains your own user name, and only once per command. Some versions of `sudo` name nobody, such as the one in newer Ubuntu. There it only offers.

## On the way to a server

- **SSH**: Postern remembers the key of each server. A new one has to be confirmed, a changed one stops the connection with a warning. An [authority](/connect/ssh#certificates) that you trust can vouch for the hosts you name, and for no others.
- **RDP**: always inside TLS. The certificate has to be valid for your computer, or be confirmed once.
- **VNC**: depends on the server, see [VNC](/connect/vnc#how-secure-is-it). Once a server has shown a certificate, nothing less is accepted from it.
- **PAM systems**: HTTPS with a valid certificate, without exceptions and without following redirects.
- **Telnet** has no protection at all.

Questions that come from a server are marked as such.

## What a remote desktop gets

- **The clipboard** as it was when you last clicked into the desktop, never a password from the vault.
- **Folders, printers, microphone and smart cards** only after you turned them on. A shared folder cannot be left through a link inside it.
- **Files that were copied there** are fetched only when you ask for them. Their names are cleaned up, so none can end up outside the folder you chose.

## Links from a website

You can let Postern take over [launches from the website of a Secret Server](/logins/delinea#launches-from-the-website). It is off until you turn it on. Any page can open such a link, so a link only ever leads to a question: Postern shows a secret, and connects after you pressed <kbd>Enter</kbd>, which does nothing in the first half second. It talks only to the Secret Servers you set up, whatever address is in the link, and the launch of somebody else is never presented as yours.

## Shared vaults

Entries that you [share](/share/) are encrypted before they leave your computer. The server passes them on and can neither read them nor let anyone in, because every app checks an owner's signature for that. It does see the names of members and when something changes. [What the server can see](/share/server#what-the-server-can-see), and [how it works](/develop/sharing).

- **Everyone in a shared vault can find out its passwords**, whatever their role. Personal logins and PAM accounts stay personal.
- **Someone who is removed** gets nothing new. What they knew, they still know, so change those passwords.
- **Someone who may edit** can change where a shared connection leads. Before your own login or PAM account goes to a new place, or around the proxy it used until now, and before a command, a tunnel or a program starts, Postern asks you.

## Updates

An update has to be signed with a key that is not part of the download, or the app refuses it. All files are built on GitHub from the public source, with a [statement you can check](/guide/install#check-a-download).

## Where it ends

Postern cannot protect you from:

- **Someone in control of your computer** while the vault is open. A program with your rights can read the memory of others.
- **A weak master password.** It can be tried as often as somebody likes, once they have the file.
- **A server you signed in to.** It gets the password, and with agent forwarding it can use your keys.
- **Someone you share a password with.** Whoever can use it can also read it.
- **Recordings as plain text**, and readable copies of them, if you choose to have those.

## Privacy

Postern sends no statistics and has no account. The only request it makes by itself asks GitHub for the newest version, and you can turn that off. If you use a shared vault, it also talks to the server that you or your team chose.

## Holes that were found

**In 0.1.0 and 0.2.0, fixed in 0.3.0:** someone at your unlocked computer could get to the sessions behind Postern's lock screen. They only had to create or open another vault there, with a password of their own. The locked vault itself stayed closed, but its open terminals and desktops could be seen and used. Now they end as soon as another vault is opened.

## Reviews

Before the first release, a separate review of the code looked for ways to attack it. It was done with an AI model, not by a security company. It found 18 problems, some of them serious. All of them were fixed before the release, and most of the attacks that worked are now [automatic tests](https://github.com/eliasthecactus/postern/blob/main/crates/core/tests/attacks.rs).

Shared vaults, their server and the platforms were reviewed the same way before they were released. Two reviews found 30 problems, among them ways to lose changes after a restored backup and to lead somebody's own login to another server. They were fixed before the release, and what does not go away is listed above and in the [limits of the design](/develop/sharing#limits-of-the-design).

No independent person has audited Postern so far.
