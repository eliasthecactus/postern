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
- **Type into all panes of this tab** sends your keys to every terminal in the tab. Good for the same change on five servers, so look twice before you press Enter.

## Full screen

<kbd>⌘↩</kbd> or <kbd>Ctrl+Shift+Enter</kbd> shows only the session you are in, on the whole screen, without sidebar, tabs or bars. So does the button in the bar at the bottom. The same keys bring you back, or **Leave full screen**, which appears when the mouse is at the top edge. While only one session is on the screen, what you type goes to that one, even if typing into all panes was turned on before.

## Several at once

Select connections with <kbd>⌘</kbd> or <kbd>Ctrl</kbd> and a click, then right-click: connect to all of them, move or delete them. A folder has **Connect to all**.

## Snippets

Text you type often, under **Settings › Snippets**. The clipboard icon at the bottom of a session types one into it.

## Passwords inside a session

When `sudo` asks for your password, Postern offers to type it: click **Type it**, or press <kbd>⌘P</kbd> or <kbd>Ctrl+Shift+P</kbd>. It uses the password you signed in with, also if you typed it yourself. After signing in with a key, it uses the one stored with the connection, if there is one. It offers nothing when `sudo` names somebody else, and does not repeat one that was refused. Some versions of `sudo` name nobody, so after an `ssh` from one server to the next, check whose password is wanted.

**Settings › Sessions** can also make it type the password right away. Think about that one: [a server can fake the question](/security#passwords-for-sudo).

The key icon types the password anywhere, for example into a locked desktop. The menu next to it copies the user name, the password or the current one-time code. Copied passwords leave the clipboard after 30 seconds, and clipboard history tools are asked not to keep them.

## Without a vault

**Connect without a vault** on the first screen opens Postern without a master password. Everything works, but nothing is written down: connections, logins and known servers are gone when you leave. There is no lock either, because there is no password to come back with. That suits a quick look at a server, or somebody else's computer.

**Save…** at the bottom left turns what you have so far into a vault, and your sessions go on.

## Locking

Postern locks itself after 15 minutes without a key press or click, or right away with <kbd>⌘L</kbd> or <kbd>Ctrl+Shift+L</kbd>. Your sessions keep running behind the lock, but take no input until you are back. If somebody opens another vault instead, they end.

You can unlock with [Touch ID or Windows Hello](/security#touch-id-and-windows-hello) instead of the master password.

## Wake a computer

With a MAC address on the connection, **Wake up** in its menu sends a Wake-on-LAN packet. That works within the same network only.

## Is it up?

**Settings › Sessions › Show which hosts answer** tries the port of every connection once a minute and marks those that respond. It is off by default, because some networks see that as a port scan.

## Session logs

**Record the output to a file** on a connection writes everything the server prints into a text file on your computer. The files are not encrypted, so think about what ends up in them.
