# Files (SFTP)

**Browse files** opens the files of an SSH server, in its own tab or next to its terminal, without signing in again. The type **SFTP** opens them directly.

![The file browser](/screens/files.webp)

- Drag files from your computer into the window to upload them. Folders work too.
- Double-click a text file to edit it on the server, up to 2 MB. If someone else changed it in the meantime, Postern says so instead of overwriting their work.
- Right-click for everything else: rename, permissions, download, delete.

## Your computer beside the server

The button with the two columns puts the files of your computer next to those of the server. Drag from one side to the other, or use the menu.

## Copy and paste

| From | To | How |
|---|---|---|
| A folder on the server | Another one there, or on another server | <kbd>⌘C</kbd> or <kbd>Ctrl+C</kbd>, then <kbd>⌘V</kbd> or <kbd>Ctrl+V</kbd> in the other place. <kbd>X</kbd> moves instead. |
| Your computer | A server | Copy the files in Finder or the Explorer, and paste them in the file browser |
| A server | Finder, the Explorer, an e-mail | **Copy for other programs** in the menu. Postern fetches the files first and tells you when they can be pasted. |

From one server to another, the files go through your computer. The two servers need not know each other.

## Edit in your own editor

**Edit in my own editor** downloads the file, opens it, and sends it back every time you save, until you close the file browser. If the file changed on the server in the meantime, Postern asks before it replaces that version.

Choose the program under **Settings › Sessions › Your own editor**. Without one, Postern takes the usual text editor of your system. Files up to 100 MB work.

The copy is in a temporary folder that only you can read, and is deleted afterwards.

## Synchronise folders

**Synchronise folders…** makes one folder like the other, in the direction you choose. Postern compares them by size and time, shows what it would do, and does exactly that after you agreed.

- A file that is **newer in the target** was changed there after the copy here was made. It is left alone unless you turn on the switch for it.
- What is **only in the target** stays, unless you choose to delete it. On your computer it goes to the trash. On a server it is gone.
- Links are skipped.

## Good to know

- If a file with the same name exists, Postern asks: replace it, keep both, or skip it. **Keep both** turns `report.pdf` into `report (2).pdf`.
- The new file replaces the old one only once it is complete. When the connection breaks, the old one is still there.
- A file that is replaced keeps its permissions, and its owner if the server allows that.
- Every transfer has a button that stops it.
- Links inside a folder are skipped when you copy the folder.
- Deleting happens on the server and cannot be undone.
