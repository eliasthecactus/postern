# From the command line

```bash
postern alice@web01.example.com
postern rdp://desk.example.com
postern --open Production/web01
```

If Postern is running, its window opens what you ask for. If not, it starts.

| | |
|---|---|
| `postern <address>` | Connects to an address: `host`, `user@host:port`, or one that starts with `ssh://`, `sftp://`, `rdp://`, `vnc://`, `telnet://`, `http://` or `https://` |
| `-o`, `--open <name>` | Opens a saved connection. If several have the same name, put the folder in front: `Production/web01` |
| `--files` | Shows the files of the server instead of a terminal (SSH only) |
| `--tunnels` | Starts the tunnels of a saved connection (SSH only) |
| `--vault <file>` | Uses this vault file |
| `--no-vault` | Connects [without a vault](/guide/everyday#without-a-vault) |
| `--help`, `--version` | Shows a text and ends |

There is no option for a password, because other programs on your computer can read the command line. Postern asks for it, or takes it from the vault.

While the vault is locked, the window waits until you unlock it, or choose **Connect without a vault**. Something from the command line never ends a session that is running.

## Where the command is

**Linux**: `postern` works right away with the `.deb` and `.rpm` packages.

**macOS**: add this line to `~/.zshrc`, then open a new terminal.

```bash
postern() { /Applications/Postern.app/Contents/MacOS/postern "$@" &! }
```

**Windows**: the program is in `%LOCALAPPDATA%\Postern`. Add that folder to your `PATH`, or make a shortcut with the address behind the program:

```text
%LOCALAPPDATA%\Postern\postern.exe --open Production/web01
```
