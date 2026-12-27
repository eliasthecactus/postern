# Contributing

Bug reports, ideas and pull requests are welcome. For something larger, open an issue first, so that we can agree on the direction before you spend your evening on it.

## Setting up

You need [Node.js 24](https://nodejs.org), [Rust](https://rustup.rs) (the right version installs itself) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system. On Debian and Ubuntu, `scripts/linux-packages.sh` installs them.

```bash
npm install
npm run tauri dev
```

## The parts

| Folder | What it is |
|---|---|
| `crates/core` | The engine: vault, protocols, PAM connectors, importers. It knows nothing about the interface. |
| `crates/share` | Keys, invites and the list of members of shared vaults, used by app and server. |
| `crates/server` | `postern-server`, which passes changes of shared vaults on. |
| `src-tauri` | The desktop app around it: windows, menus, updates. |
| `src` | The interface, in React and TypeScript. |
| `crates/devbridge` | Lets a normal browser use the engine during development and in tests. Never part of a release. |
| `docs` | The documentation site. |

## Checks

```bash
npm run check          # formatting, lint, types
npm test               # interface logic
cargo test             # the engine, without servers
```

With Docker you can test against real SSH, RDP, VNC and Telnet servers, proxies and a secrets server:

```bash
scripts/testbed.sh start
POSTERN_TESTBED=1 cargo test -p postern-core
POSTERN_TESTBED=1 npm run test:e2e
scripts/testbed.sh stop
```

## House rules

- A change to a protocol or to the vault comes with a test.
- Secrets never go to the interface unless the user asked to see one, and never into logs or error messages.
- Error messages say what happened and what to do next, in plain words.
- Users should read about it? Add a line under "Unreleased" in `CHANGELOG.md`.
