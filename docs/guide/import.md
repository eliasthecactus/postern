# Move from another tool

**Settings › Import and export › Choose a file**. Postern recognises the format by itself, shows what is inside, and adds nothing before you agree.

![Import and export](/screens/import.webp)

| From | What to choose |
|---|---|
| **mRemoteNG** | `confCons.xml`. Passwords come along, also from files with a password of their own and from fully encrypted ones. The file must use AES-GCM, which is the default. |
| **Royal TS and TSX** | The document (`.rtsz`) saved without a document password, or a JSON export. The document hides its passwords from other programs, so only the JSON export brings them along. |
| **Remote Desktop Manager** | An export as XML (`.rdm`) or JSON |
| **PuTTY** | The registry branch, exported as below |
| **OpenSSH** | `~/.ssh/config`, with jump hosts, tunnels and keys |
| **.rdp files** | One at a time |
| **CSV** | Any table with a column for the host |

Everything arrives in a folder you choose, and never replaces what is there.

## PuTTY

Run this on the computer with PuTTY, then import `putty.reg`:

```powershell
reg export HKCU\Software\SimonTatham\PuTTY\Sessions putty.reg
```

PuTTY stores no passwords, so there are none to bring along. Keys in `.ppk` files are read when you add them to a credential.

## CSV

The first row names the columns. Only `host` is required. Comma and semicolon both work.

```csv
name,host,port,protocol,username,password,domain,folder,tags,notes
web-01,10.0.1.10,22,ssh,ops,,,Zürich/Web,"prod linux",
dc-01,10.0.1.5,,rdp,administrator,,EXAMPLE,Zürich,,Domain controller
```

`folder` creates folders, with `/` between levels. Delete the file afterwards if it has passwords in it.

## Files from others

An imported file can do more than list hosts. The preview therefore names what would happen by itself later: commands that run after signing in, tunnels, agent forwarding, programs, and the PAM systems that logins would be requested from.

A file can never use logins it does not contain. Where it refers to one, Postern asks you instead.

## Export

- **Encrypted export** is a full copy with a password of its own, for another computer.
- **Plain export without secrets** leaves out every password and key.
