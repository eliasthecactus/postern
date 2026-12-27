# Everyday use

![Two sessions side by side](/screens/main-dark.webp)

The arch next to a connection glows while it is open.

## Find

The filter above the tree looks at names, hosts, tags and notes. <kbd>⌘K</kbd> or <kbd>Ctrl+Shift+K</kbd> opens the palette, which finds connections from anywhere and connects to addresses you type.

Give the servers you use all day a star. They are on the start page, next to the most recent ones.

## Tabs and splits

- **Split right** or **Split down** in the bar at the bottom puts another connection next to the current one. Desktops and terminals can share a tab.
- **Drag a tab** into the window, to the side where you want it. If it is the open tab, the one you used before goes to the other side.
- **Drag the title of a pane** to another side, or up to the tabs to give it a tab of its own.
- **Drag a connection** from the tree next to a session to open it there.
- To reach another tab while you drag, rest on it for a moment. <kbd>Esc</kbd> stops.
- Drag tabs along the bar to sort them. Right-click one for more.
- A dot on a tab means that something new was printed there.
- Files can be dropped into a terminal. On a server, Postern offers to upload them, and a local shell gets their paths.
- **Type into all panes of this tab** sends your keys to every terminal in the tab. Good for the same change on five servers, so look twice before you press Enter.

## Full screen

<kbd>⌘↩</kbd> or <kbd>Ctrl+Shift+Enter</kbd> shows only the session you are in, on the whole screen, without sidebar, tabs or bars. So does the button in the bar at the bottom. The same keys bring you back, or **Leave full screen**, which appears when the mouse is at the top edge. While only one session is on the screen, what you type goes to that one, even if typing into all panes was turned on before.

## Workspaces

**Save the open tabs as a workspace…** on the start page keeps what is open, with the splits. One click opens all of it again. A workspace is part of the vault, so it is there on your other computers too. It has only the connections in it, not what was on their screens.

After a restart, the start page offers the tabs from last time. **Settings › Sessions › Open the tabs from last time** opens them right after unlocking.

## Several at once

Select connections with <kbd>⌘</kbd> or <kbd>Ctrl</kbd> and a click, then right-click: connect to all of them, move or delete them. A folder has **Connect to all**.

**Edit together…** changes them at once: folder, login, route, port, colour, tags, favourites and recording. What you leave alone stays as it is on each of them.

## Copy and paste

| Where | What it does |
|---|---|
| In the tree | <kbd>⌘C</kbd> and <kbd>⌘V</kbd>, or <kbd>Ctrl+C</kbd> and <kbd>Ctrl+V</kbd>, duplicate connections and folders. In another program, the same copy is a list of addresses, without passwords. A list of addresses can be pasted into the tree too. |
| In a terminal | Text both ways, and [files](/connect/ssh#copy-and-paste) |
| In the file browser | [Files](/connect/sftp#copy-and-paste), also from and to other programs |
| On a remote desktop | [Text, pictures and files](/connect/rdp#the-clipboard) |
| VNC and Guacamole | Text |

**Clipboard** in the bar below a remote screen has the same as a menu, if the keys go to the other side.

## Deleted by mistake

After deleting, **Undo** is in the message for a few seconds. Later, **Settings › Trash** has what was deleted in the last 30 days, and puts it back where it was. For anything older there are [backups](/vault-file#backups).

## Snippets

Text you type often, under **Settings › Snippets**. The clipboard icon at the bottom of a session types one into it.

| In the text | Becomes |
|---|---|
| `{host}` `{port}` `{username}` `{domain}` `{name}` | What the connection has |
| `{ask:Service}` | What you type when the snippet is used. `Service` is the name of the field. |

Other braces are left alone, because shells have uses for them.

## One command on many servers

**Run a command…** in the menu of a folder or of selected connections, or the button next to a snippet, opens it. Choose the servers and the command, and see what each one answered and which ones failed.

- It works with SSH connections, eight at a time.
- Nobody can answer questions there, so a command that asks for something ends. For `sudo`, the account needs `NOPASSWD`.
- Servers that need a password or a one-time code, or show an unknown key, ask you first, as always.
- **Again on the … that failed** repeats it for those only.

The placeholders are filled in for each server. A name with characters that mean something to a shell, such as `;` or `$`, is not filled in: that server is left out and the list says why. What you type for `{ask:…}` goes in as it is.

## Passwords inside a session

When `sudo` asks for your password, Postern offers to type it: click **Type it**, or press <kbd>⌘P</kbd> or <kbd>Ctrl+Shift+P</kbd>. It uses the password you signed in with, also if you typed it yourself. After signing in with a key, it uses the one stored with the connection, if there is one. It offers nothing when `sudo` names somebody else, and does not repeat one that was refused. Some versions of `sudo` name nobody, so after an `ssh` from one server to the next, check whose password is wanted.

**Settings › Sessions** can also make it type the password right away. Think about that one: [a server can fake the question](/security#passwords-for-sudo).

The key icon types the password anywhere, for example into a locked desktop. The menu next to it copies the user name, the password or the current one-time code. Copied passwords leave the clipboard after 30 seconds, and clipboard history tools are asked not to keep them.

## Without a vault

**Connect without a vault** on the first screen opens Postern without a master password. Everything works, but nothing is written down: connections, logins and known servers are gone when you leave. There is no lock either, because there is no password to come back with. That suits a quick look at a server, or somebody else's computer.

**Save…** at the bottom left turns what you have so far into a vault, and your sessions go on.

## Locking

Postern locks itself after 15 minutes without a key press or click, or right away with <kbd>⌘L</kbd> or <kbd>Ctrl+Shift+L</kbd>. Your sessions keep running behind the lock, but take no input until you are back. If one loses its connection in the meantime, it comes back after you unlock. If somebody opens another vault instead, they end.

**Settings › Security › Lock together with the computer** also locks Postern when the screen is locked or the computer goes to sleep. On Linux this needs a desktop with systemd.

You can unlock with [Touch ID or Windows Hello](/security#touch-id-and-windows-hello) instead of the master password.

## Wake a computer

With a MAC address on the connection, **Wake up** in its menu sends a Wake-on-LAN packet. That works within the same network only.

## Is it up?

**Settings › Sessions › Show which hosts answer** tries the port of every connection once a minute and marks those that respond. It is off by default, because some networks see that as a port scan.

## Recordings

**Record the output** on a connection keeps everything the server prints. The bar at the bottom of a terminal can start and stop it for one session, and shows a red dot as long as it runs.

**Settings › Recordings** has all of them:

- **Search in all recordings** finds a line in any of them, and shows it in its place.
- **Play** shows the session as it was, faster if you like. Long pauses are cut short.
- **Save a copy…** writes readable text for somebody else.

Recordings are encrypted, and only your vault opens them. If other programs have to read them, turn on **Settings › Sessions › Keep them as plain text**.

What you type is not recorded by itself, but servers print most of it back. Passwords are usually left out, because servers do not show them.
