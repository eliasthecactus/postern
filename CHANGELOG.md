# Changelog

Versions follow [Semantic Versioning](https://semver.org). A new major version means that an older Postern cannot open the vault any more. As long as the first number is 0, this can happen with the second one too.

## [Unreleased]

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
