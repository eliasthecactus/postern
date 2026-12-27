# Everyday use

![Two sessions side by side](/screens/main-dark.webp)

The arch next to a connection glows while it is open.

## Find

The filter above the tree looks at names, hosts, tags and notes. <kbd>⌘K</kbd> or <kbd>Ctrl+Shift+K</kbd> opens the palette, which finds connections from anywhere and connects to addresses you type.

Give the servers you use all day a star. They are on the start page, next to the most recent ones.

## Tabs and splits

- **Split right** or **Split down** in the bar at the bottom puts another connection next to the current one. Desktops and terminals can share a tab.
- Drag tabs to sort them. Right-click one for more, for example to move a pane into its own tab.
- A dot on a tab means that something new was printed there.
- **Type into all panes of this tab** sends your keys to every terminal in the tab. Good for the same change on five servers, so look twice before you press Enter.

## Several at once

Select connections with <kbd>⌘</kbd> or <kbd>Ctrl</kbd> and a click, then right-click: connect to all of them, move or delete them. A folder has **Connect to all**.

## Snippets

Text you type often, under **Settings › Snippets**. The clipboard icon at the bottom of a session types one into it.

## Passwords inside a session

The key icon types the stored password, for `sudo` or a locked desktop. The menu next to it copies the user name, the password or the current one-time code. Copied passwords leave the clipboard after 30 seconds, and clipboard history tools are asked not to keep them.

## Locking

Postern locks itself after 15 minutes without a key press or click, or right away with <kbd>⌘L</kbd> or <kbd>Ctrl+Shift+L</kbd>. Your sessions keep running behind the lock, but take no input until you are back.

## Wake a computer

With a MAC address on the connection, **Wake up** in its menu sends a Wake-on-LAN packet. That works within the same network only.

## Is it up?

**Settings › Sessions › Show which hosts answer** tries the port of every connection once a minute and marks those that respond. It is off by default, because some networks see that as a port scan.

## Session logs

**Record the output to a file** on a connection writes everything the server prints into a text file on your computer. The files are not encrypted, so think about what ends up in them.
