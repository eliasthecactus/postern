<div align="center">

<img src="docs/public/icon.png" width="96" alt="">

# Postern

**All your servers behind one door.**

SSH, remote desktops, files and consoles in one window, with an encrypted vault and logins straight from your PAM system.<br>
Free and open source, for Linux, Windows and macOS.

[Download](https://github.com/eliasthecactus/postern/releases/latest) · [Documentation](https://eliasthecactus.github.io/postern/) · [What is new](CHANGELOG.md)

[![CI](https://github.com/eliasthecactus/postern/actions/workflows/ci.yml/badge.svg)](https://github.com/eliasthecactus/postern/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/eliasthecactus/postern?color=f3a83b)](https://github.com/eliasthecactus/postern/releases/latest)
[![License](https://img.shields.io/github/license/eliasthecactus/postern?color=555)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/public/screens/main-light.webp">
  <img src="docs/public/screens/main-dark.webp" alt="Two SSH sessions side by side, with the connection tree on the left">
</picture>

</div>

## What it does

- **Connects to nearly everything**: SSH, SFTP, RDP, VNC, Telnet, serial ports, web pages, local shells and external programs, in tabs and splits.
- **Shows what is there**: the machines of Proxmox VE, vCenter, ESXi and Hyper-V, of Amazon, Azure and Google, the containers of Docker and Kubernetes, and the connections of Apache Guacamole.
- **Opens secrets of Delinea Secret Server** right from its folders or the search, also through a distributed engine.
- **Gets logins from where they belong**: Delinea Secret Server and Platform, CyberArk, HashiCorp Vault, OpenBao, 1Password and Bitwarden. Fetched when you connect, handed back when you are done, never written down.
- **Works for a team**: a [shared vault](https://eliasthecactus.github.io/postern/share/) keeps everyone's connections the same. With invites, approval and roles, over a small server of your own that cannot read any of it.
- **Moves files**: your computer beside the server, copy and paste in both directions, folders kept the same, and your own editor for what is on the other side.
- **Goes the long way round**: jump hosts behind jump hosts, SOCKS and HTTP proxies, tunnels, RD Gateway. For RDP and VNC too.
- **Saves you typing**: a login or a jump host on a folder applies to everything in it. One-time codes answer themselves, `sudo` gets its password with one click, and one command runs on as many servers as you like.
- **Opens quickly**: with Touch ID or Windows Hello, [from the command line](https://eliasthecactus.github.io/postern/guide/command-line), or without a vault when you only need one connection.
- **Reads your old files**: mRemoteNG, Royal TS and TSX, Remote Desktop Manager, PuTTY, OpenSSH, `.rdp` and CSV.
- **Forgives**: deleted connections wait in a trash, backups go back a year, and recordings of a terminal are encrypted, searchable and can be played back.
- **Updates itself**, from the releases here, and only with a valid signature.

<table>
  <tr>
    <td><img src="docs/public/screens/rdp-dark.webp" alt="A remote desktop in a tab"></td>
    <td><img src="docs/public/screens/pam-login.webp" alt="Choosing a login from Secret Server for a whole folder"></td>
  </tr>
  <tr>
    <td><img src="docs/public/screens/shares.webp" alt="A shared vault with its members and an open request"></td>
    <td><img src="docs/public/screens/host-key.webp" alt="The question before the first connection to a server"></td>
  </tr>
</table>

## Install

| | |
|---|---|
| **Windows** 10, 11 | `…_x64-setup.exe` |
| **macOS** 11 or newer | `…_aarch64.dmg` for Apple silicon, `…_x64.dmg` for Intel |
| **Linux** | `.deb`, `.rpm` or `.AppImage`, for x64 and ARM64 |
| **Server** for shared vaults | `ghcr.io/eliasthecactus/postern-server`, or `postern-server-…` for Linux and Windows. [How to run it](https://eliasthecactus.github.io/postern/share/server) |

All of them are on the [release page](https://github.com/eliasthecactus/postern/releases/latest).

Windows and macOS warn at the first start, because the builds carry no paid certificate from Microsoft or Apple. [How to open it, and how to check the download first](https://eliasthecactus.github.io/postern/guide/install).

## Security

The vault is always encrypted (Argon2id, XChaCha20-Poly1305). Servers have to show the same key as last time. Passwords stay in the Rust engine, and the interface learns only that there is one. What you share is encrypted before it leaves your computer. Nothing about you is sent anywhere.

[How it works, and where it ends](https://eliasthecactus.github.io/postern/security). Found a hole? Please [report it privately](https://github.com/eliasthecactus/postern/security/advisories/new).

## Good to know

- Postern is young. Keep your old tool around for a while.
- **Delinea**, **Proxmox**, **Guacamole** and **OpenBao** were tried with real systems. The connector for **CyberArk** was built from the public API documentation and tested against a simulated server, and **vCenter** against VMware's simulator. [Tell us how it went](https://github.com/eliasthecactus/postern/issues) if you use them.
- **Hyper-V, Kubernetes and the clouds** are new, and were tested with recorded answers of their programs only.
- RDP in a tab uses one monitor. One switch opens such a connection in your system's own client instead.

## Build it yourself

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 22 or newer and the [system packages of Tauri](https://tauri.app/start/prerequisites/).

```bash
npm install && npm run tauri dev
```

[CONTRIBUTING.md](CONTRIBUTING.md) explains the tests, and [the documentation](https://eliasthecactus.github.io/postern/develop/architecture) how it is built.

## Thanks

Postern stands on [Tauri](https://tauri.app), [russh](https://github.com/Eugeny/russh), [IronRDP](https://github.com/Devolutions/IronRDP), [noVNC](https://github.com/novnc/noVNC) and [xterm.js](https://xtermjs.org). It was inspired by Royal TSX, mRemoteNG and Remote Desktop Manager, and is not connected to any of them.

[MIT](LICENSE). noVNC is under the MPL 2.0, and the [Guacamole client](https://guacamole.apache.org) under the Apache License 2.0.
