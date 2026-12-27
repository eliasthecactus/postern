# How it is built

Postern is a [Tauri](https://tauri.app) app: an engine in Rust, and an interface in React that runs in the system's own web view.

```
src/                 the interface
   │  call, listen, session
src-tauri/           the shell: windows, menus, updates
   │
crates/core/         the engine
   ├── vault/        the encrypted file
   ├── beside.rs     history and open tabs, in a file next to it
   ├── recording.rs  what terminals showed, encrypted
   ├── session/      ssh, files, rdp, vnc, telnet, serial, pty
   ├── pam/          delinea, cyberark, hashicorp, op and bw
   ├── import/       other tools' files
   ├── platform/     guacamole, proxmox, vsphere, and the programs of docker, kubernetes, hyper-v and the clouds
   ├── share/        shared vaults: merging, rules, the connection to the server
   └── net/          tcp, proxies, tls
crates/biometry/     Touch ID (in Swift, Apple offers nothing else) and Windows Hello
crates/share/        keys, invites and the signed list of members, for app and server
crates/server/       postern-server
crates/devbridge/    the engine behind a WebSocket, for tests
```

## The line between interface and engine

The interface is the part that shows text from servers, so it is trusted least.

- It gets the vault with every secret replaced by "set" or "empty".
- It opens a session by naming a connection. The engine looks up the login, and the password never passes through the interface.
- It has no access to files, processes or the network, only to the engine's methods.

## Protocols

| | Library |
|---|---|
| SSH, SFTP | [russh](https://github.com/Eugeny/russh) |
| RDP | [IronRDP](https://github.com/Devolutions/IronRDP) |
| VNC | [noVNC](https://github.com/novnc/noVNC) for the picture. The engine does the sign-in. |
| Terminal | [xterm.js](https://xtermjs.org) |

For VNC, the engine signs in to the server and then tells noVNC that no login is needed. That way, the password stays in the engine here too.

## Tests

| | What it covers |
|---|---|
| `cargo test` | The engine alone, simulated PAM systems, and attacks that must fail |
| `scripts/testbed.sh` | Containers with real servers: OpenSSH, xrdp, FreeRDP, TigerVNC, Telnet, proxies, OpenBao, Guacamole, VMware's vCenter simulator, and a stand-in for Proxmox |
| `scripts/server-check.sh` | The server as a system service and as a container |
| `npm run test:e2e` | The real interface with the real engine, in a browser. `POSTERN_GROUP=1 npm run test:e2e tabs lock` runs some of them on their own ports, so several groups can go side by side. |
| `tests/smoke` | The finished app on Linux, Windows and macOS |

All of them run for every change. [CONTRIBUTING.md](https://github.com/eliasthecactus/postern/blob/main/CONTRIBUTING.md) has the commands.

## Try the interface in a browser

```bash
npm run bridge
```

This starts the engine and the interface at `http://localhost:1420`. The engine can run commands, so it listens on your computer only, refuses other web pages, and has a new token every time.
