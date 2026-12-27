# Serial, Telnet and others

## Serial ports

For switches, routers and boards with a console port. Choose the port from the list or type it (`/dev/ttyUSB0`, `/dev/cu.usbserial-10`, `COM3`). Speed, data bits, parity, stop bits and flow control are there too. 9600 and 115200 with 8N1 cover most devices.

"Permission denied" on Linux means that your user is not in the group `dialout`, see [Install](/guide/install#linux).

## Telnet

For equipment that knows nothing else. Telnet encrypts nothing, not even the password. Use it on a separate management network, or through a [jump host](/connect/routes#jump-hosts).

Postern does not sign in by itself, because any server could print "Password:" to get one. The key icon types the stored password when you decide so.

## Web pages

Opens the address in a private window without access to the rest of Postern. It forgets its cookies when it closes. **Open in the default browser** uses yours instead.

## This computer

A local shell: PowerShell, `zsh`, WSL (`wsl.exe`) or whatever you enter, in a folder of your choice.

## External programs

Starts a program with the details of the connection filled in.

| Placeholder | Becomes |
|---|---|
| `{host}` | The host |
| `{port}` | The port |
| `{username}` | The user name of the login |
| `{domain}` | Its domain |
| `{name}` | The name of the connection |

For example, `/usr/bin/psql` with the arguments `-h`, `{host}`, `-U` and `{username}`, one per line.

There is no `{password}`. Every user of a computer can read the command lines of running programs.

Postern asks before it runs a command for the first time, and again when the command changes. A vault from someone else cannot start something you have not seen.
