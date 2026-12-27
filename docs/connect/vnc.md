# VNC

Works with TigerVNC, TightVNC, RealVNC, UltraVNC, QEMU, macOS Screen Sharing and others.

## How secure is it?

That depends on the server, and Postern always picks the best it offers.

| The server offers | What that means |
|---|---|
| VeNCrypt with a certificate | Encrypted. Postern remembers the certificate, and from then on accepts nothing less from this server. |
| macOS account | The password is protected on the way, the picture is not. |
| VNC password | Only eight characters count, and the picture is not encrypted. |
| None | Anyone who reaches the port is in. |

For everything but the first, send the connection through an [SSH jump host](/connect/routes#jump-hosts). Then all of it is encrypted, as far as that host.

## Options

- **View only** shows the screen and sends nothing.
- **Leave others connected** shares the desktop with viewers that are already there.
- **Picture quality** trades sharpness for speed.

If the server allows it, the desktop follows the size of the window.
