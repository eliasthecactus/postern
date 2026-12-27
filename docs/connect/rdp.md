# Remote desktop (RDP)

Windows desktops and servers, xrdp, GNOME Remote Desktop and others, inside a tab.

![A remote desktop in a tab](/screens/rdp-dark.webp)

## Options

| Option | What it does |
|---|---|
| Match the size of the window | The desktop follows when you resize. Otherwise it keeps the width and height you set. |
| Share the clipboard | Text in both directions |
| Play sound | Plays what the server plays |
| Network Level Authentication | Signs in before the desktop appears. Leave it on, except for servers that do not know it. |
| Administrative session | The console session, as with `mstsc /admin` |
| Remote Desktop Gateway | Its address, and a login of its own if it needs one |

## The clipboard

An RDP server can ask for your clipboard at any moment, not only when you paste. Postern therefore gives it only what you had copied when you last clicked into the desktop, and never a password that was copied from the vault. To get such a password across, use **Type the stored password**, or **Type the clipboard as keystrokes** in the menu next to it.

## Certificates

Most Windows servers show a certificate they made themselves. Postern shows its fingerprint once and remembers it. With certificates from your own authority, installed on your computer, there is no question at all.

## The system's own client

**Use the system's own RDP client** opens the connection in Windows App, `mstsc` or FreeRDP. Choose it for what the built-in one does not do yet:

- Several monitors
- Drives, printers, smart cards, microphones and cameras of your computer on the server
- RemoteApp

That client asks for the password itself, because the file it is started with could be read by others.

## Special keys

**Send Ctrl+Alt+Del** is in the bar at the bottom. On a Mac, **Settings › Sessions › Use Cmd as Ctrl in remote desktops** makes <kbd>⌘C</kbd> copy in Windows.
