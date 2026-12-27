# Remote desktop (RDP)

Windows desktops and servers, xrdp, GNOME Remote Desktop and others, inside a tab.

![A remote desktop in a tab](/screens/rdp-dark.webp)

## Options

| Option | What it does |
|---|---|
| Match the size of the window | The desktop follows when you resize. Otherwise it keeps the width and height you set. |
| Share the clipboard | Text and pictures in both directions, and files if you leave that on |
| Play sound | Plays what the server plays |
| Let it use the microphone | The server can listen for as long as you are connected |
| Shared folders | Folders of your computer that appear on the desktop, each with a name, and read only if you want |
| Print here | The desktop gets a printer that prints on yours |
| Use the smart cards of this computer | On Windows only |
| Network Level Authentication | Signs in before the desktop appears. Leave it on, except for servers that do not know it. |
| Administrative session | The console session, as with `mstsc /admin` |
| Remote Desktop Gateway | Its address, and a login of its own if it needs one |

## The clipboard

An RDP server can ask for your clipboard at any moment, not only when you paste. Postern therefore gives it only what you had copied when you last clicked into the desktop, and never a password that was copied from the vault. To get such a password across, use **Type the stored password**, or **Type the clipboard as keystrokes** in the menu next to it.

**Files** can be copied too. Copy them in Finder or the Explorer, click into the desktop and paste. In the other direction, Postern shows a bar when somebody copied files there: **Copy to this computer** makes them ready to be pasted, **Save to…** puts them into a folder. Until you choose, nothing is fetched, because a server could offer anything.

xrdp remembers what the first program that connected to a desktop could do, for as long as that desktop runs. If files cannot be pasted there after an update of Postern, sign out of the desktop once and connect again.

## Folders, printers and the microphone

These give the server something of your computer, so all of them are off until you turn them on for a connection or a folder.

- A **shared folder** appears under **This PC** on the desktop. Everything that runs there can change and delete the files in it, unless it is **Read only**. Share the smallest folder that does the job. xrdp can show it too, if it was built with that.
- **Print here** works on Windows with every printer. On macOS and Linux, the server gets one printer that prints on your default one.
- In a [shared vault](/share/), folders of your computer are never part of what others get, and theirs never reach you.

## Certificates

Most Windows servers show a certificate they made themselves. Postern shows its fingerprint once and remembers it. With certificates from your own authority, installed on your computer, there is no question at all.

## The system's own client

**Use the system's own RDP client** opens the connection in Windows App, `mstsc` or FreeRDP. Choose it for what the built-in one does not do yet:

- Several monitors. **Use all monitors** is in the options as soon as the system's own client is on.
- Smart cards on macOS and Linux
- Cameras
- RemoteApp

That client asks for the password itself, because the file it is started with could be read by others.

## Special keys

**Send Ctrl+Alt+Del** is in the bar at the bottom. On a Mac, **Settings › Sessions › Use Cmd as Ctrl in remote desktops** makes <kbd>⌘C</kbd> copy in Windows.
