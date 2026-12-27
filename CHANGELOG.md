# Changelog

Versions follow [Semantic Versioning](https://semver.org). A new major version means that an older Postern cannot open the vault any more. As long as the first number is 0, this can happen with the second one too.

## [Unreleased]

## [0.3.0] - 2026-12-27

### Security
- **Sessions behind the lock screen were reachable.** Whoever sat at your computer could create or open another vault at the lock screen and then see and use the sessions of the locked one. They now end when another vault is opened. This affects 0.1.0 and 0.2.0, so please update.
- A leftover from development let the interface ask the engine for the stored secrets of a shared entry. Nothing used it, and it is gone. This affects 0.2.0

### Added
- Browse the folders of Delinea Secret Server and Platform in the sidebar, search their secrets with ⌘K or Ctrl+Shift+K, and [open them right away](https://eliasthecactus.github.io/postern/logins/delinea#open-a-secret) with the computer that is stored with them
- Sessions through the SSH and RDP proxy of Secret Server and its distributed engines
- Launches from the website of Secret Server can open in Postern instead of Delinea's launcher. Off until you turn it on
- Full screen for a single session, without sidebar, tabs or bars: ⌘↩ or Ctrl+Shift+Enter
- Touch ID and Windows Hello open the vault. On Linux there is no common way to do this
- Connections without a vault: nothing is saved, unless you turn it into a vault later
- Start connections [from the command line](https://eliasthecactus.github.io/postern/guide/command-line), such as `postern alice@web01` or `postern --open Production/web01`
- When `sudo` asks for the password, Postern offers to type it, also with the shortcut ⌘P or Ctrl+Shift+P
- Drag the title of a pane to move it or to give it its own tab, and drag connections from the tree next to a session

### Changed
- The key icon asks first when nothing on the screen wants a password

### Fixed
- A secret with a check-out was not given back when the sign-in to Secret Server had ended before the session did
- Bold letters in the terminal could sit lower than the others, until the window was resized
- Deleting or leaving a shared vault and keeping its entries could lose them here, if the connection broke at the moment the server was told. They are kept now. This affects 0.2.0
- The open tab could not be dragged to a side to split the window, only the others
- A password inside an address, such as `ssh://alice:secret@web01`, showed up in the title of the tab. It is left out now
- The switch for the place of a new vault looked unfinished

## [0.2.0] - 2026-12-27

**Update all your computers.** A vault with something shared or a platform in it cannot be opened with 0.1.0 any more.

### Shared vaults
- Share a folder with others: what one adds, changes or removes reaches everyone, and it keeps working offline
- Invites that work at once or only after your approval, with three roles: can use, can edit, owner
- A login of your own on shared connections, and shared PAM systems where everyone signs in as themselves
- Postern asks before your own login, a command or a tunnel follows a change that somebody else made
- `postern-server`, a small server to run yourself, which stores only encrypted data

### Platforms
- Apache Guacamole: a folder shows the connections of your account and opens them in tabs
- Proxmox VE: machines, containers and nodes with their consoles and power switches, with a login, one-time codes or an API token
- vCenter and ESXi: machines with their power switches, SSH or RDP with the address from VMware Tools, and consoles in VMware's own programs

## [0.1.0] - 2026-12-27

The first release.

### Connections
- SSH with tabs, splits, search, snippets, session logs and input to several terminals at once
- SFTP file browser with an editor, drag and drop, and folder transfers
- RDP with NLA, clipboard, sound, a desktop that follows the window, and Remote Desktop Gateway
- VNC with password, TLS and user logins
- Telnet, serial ports, local shells, web pages and external programs
- Jump hosts, SOCKS5 and HTTP proxies for every network protocol, and SSH tunnels in all three directions

### Logins
- An encrypted vault, with folders that pass logins and routes on to everything inside
- Logins from Delinea Secret Server and Platform, CyberArk, HashiCorp Vault, OpenBao, 1Password and Bitwarden, fetched at the moment of connecting
- SSH keys, the SSH agent, and one-time codes that are answered for you

### Moving in
- Import from mRemoteNG, Royal TS and TSX, Remote Desktop Manager, PuTTY, OpenSSH, .rdp files and CSV
