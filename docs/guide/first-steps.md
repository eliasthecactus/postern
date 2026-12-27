# First steps

## Create the vault

The first start asks for a **master password**. It encrypts everything Postern stores: connections, logins, keys and notes.

::: warning Nobody can reset it
There is no recovery. Without the master password the vault stays closed, for you too. Write it down and keep it somewhere safe, or keep it in a password manager.
:::

Four or five random words are easier to type than `Tr0ub4dor&3`, and stronger.

Only want to connect somewhere quickly? **Connect without a vault** needs no password and [saves nothing](/guide/everyday#without-a-vault).

## Connect right away

The field on the start page takes an address: `root@web01`, `web01:2222`, or `rdp://dc01`. The same works everywhere with <kbd>⌘K</kbd> or <kbd>Ctrl+Shift+K</kbd>.

![The palette finds connections as you type](/screens/palette.webp)

## Trust a server once

On first contact, Postern shows the fingerprint of the server's key. Compare it with one you got from the server's administrator, then choose **Trust and connect**.

![Postern shows the key of a server it does not know yet](/screens/host-key.webp)

From then on the server has to show the same key. If it shows another one, Postern stops before it sends any password, and tells you.

## Store a connection

<kbd>⌘N</kbd> or <kbd>Ctrl+Shift+N</kbd> opens the editor. Choose the type, enter the host, and under **Login** say how to sign in.

## Folders pass things on

A folder can have a **login** and a **route** (a jump host or proxy). Everything inside uses them unless it says otherwise, so with a hundred servers behind one bastion you set up two things, not two hundred.

```
Customers                 login: ops, from Secret Server
├── Zürich                route: through bastion-zrh
│   ├── web-01
│   └── db-01             login: its own
└── Bern
    └── web-02
```

A setting that comes from a folder says **Inherited**, and from where.

## Next

- [Bring your connections along](/guide/import) from the tool you use today
- [Everyday use](/guide/everyday): tabs, splits, snippets and more
- [Logins](/logins/), also from a PAM system
