import {
  ArrowLeftToLine,
  ArrowRightToLine,
  ArrowUp,
  ClipboardPaste,
  Copy,
  Download,
  Eye,
  EyeOff,
  File,
  FileSymlink,
  Folder,
  FolderPlus,
  Pencil,
  RefreshCw,
  Scissors,
  ShieldCheck,
  SquareArrowOutUpRight,
  SquarePen,
  TextCursorInput,
  Trash2,
  Upload,
} from "lucide-react";
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { call } from "../lib/bridge";
import {
  changesOf,
  clipFiles,
  copyFiles,
  crumbsOf,
  dragOver,
  type FilePanel,
  panels,
  pasteFiles,
  type Side,
  sessionOf,
  useDragOver,
} from "../lib/files";
import { bytes, modeText, when } from "../lib/format";
import { pickFiles, pickFolder } from "../lib/platform";
import { ask, attempt, copyText, toast, useStore } from "../lib/store";
import type { FileEntry } from "../lib/types";
import { startDrag, under } from "../ui/drag";
import { Button, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { type OpenFile, TextEditor } from "./TextEditor";

type Sort = { key: "name" | "size" | "modified"; down: boolean };
type Listing = { path: string; parent: string | null; entries: FileEntry[] };
const PLAIN = { metaKey: false, ctrlKey: false, shiftKey: false };

type Props = {
  /** Its name in the document. */
  id: string;
  side: Side;
  /** Loads as soon as this says so, and again when it changes. */
  ready: unknown;
  /** The list next to it, and which way that is. */
  other: { id: string; toward: "left" | "right" } | null;
  title?: string;
  /** More buttons for its bar. */
  tools?: ReactNode;
};

/** The folder in a list that something would land in when it is dropped there. */
const folderAt = (x: number, y: number) => under(x, y, "folder")?.dataset.folder;

/** One list of files: of a server, or of this computer. */
export function FilePane({ id, side, ready, other, title, tools }: Props) {
  const here = side === null;
  const hovered = useDragOver((s) => s.over === id);
  const [listing, setListing] = useState<Listing | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [sort, setSort] = useState<Sort>({ key: "name", down: false });
  const [hidden, setHidden] = useState(false);
  const [editing, setEditing] = useState<OpenFile | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const anchor = useRef<string | null>(null);
  const clip = useStore((s) => (s.fileClip?.view === side && s.fileClip.cut ? s.fileClip.paths : null));
  const path = listing?.path ?? "";
  const current = useRef(path);
  current.current = path;

  const show = useCallback((result: Listing) => {
    setListing(result);
    setSelected((old) => new Set(result.entries.map((e) => e.path).filter((p) => old.has(p))));
  }, []);
  const load = useCallback(
    async (target: string) => {
      const session = sessionOf(side);
      if (session === undefined) return;
      const result = await attempt(() => call<Listing>("files.list", { id: session, path: target }));
      if (result) show(result);
    },
    [side, show],
  );
  useEffect(() => {
    if (ready) void load(current.current);
  }, [ready, load]);
  // What has just been copied shows up in the list.
  const changes = useStore(changesOf(side));
  useEffect(() => {
    if (changes && current.current) void load(current.current);
  }, [changes, load]);

  const shown = useMemo(() => {
    const visible = (listing?.entries ?? []).filter((e) => hidden || !e.name.startsWith("."));
    const compare = (a: FileEntry, b: FileEntry) =>
      sort.key === "name"
        ? a.name.localeCompare(b.name, undefined, { numeric: true })
        : (a[sort.key] ?? 0) - (b[sort.key] ?? 0);
    return visible.sort(
      (a, b) => Number(b.kind === "dir") - Number(a.kind === "dir") || (sort.down ? compare(b, a) : compare(a, b)),
    );
  }, [listing, hidden, sort]);
  const picked = shown.filter((e) => selected.has(e.path));

  const change = async (method: string, params: object) => {
    await attempt(() => call(method, { id: sessionOf(side), ...params }));
    await load(path);
  };
  const clipIt = (cut: boolean, items = picked) => {
    if (items.length)
      void clipFiles(
        side,
        items.map((e) => e.path),
        cut,
      );
  };
  const paste = (folder = current.current) => void pasteFiles(side, folder);
  const latest = useRef(clipIt);
  latest.current = clipIt;
  useEffect(() => {
    panels.set(id, {
      side,
      folder: () => current.current,
      focus: () => list.current?.focus(),
      copy: () => latest.current(false),
      paste: () => void pasteFiles(side, current.current),
      take(from, paths, x, y) {
        void copyFiles(from, paths, side, folderAt(x, y) ?? current.current);
      },
    });
    return () => void panels.delete(id);
  }, [id, side]);

  const openEntry = async (entry: FileEntry) => {
    const session = sessionOf(side);
    if (entry.kind === "dir" || entry.kind === "link") {
      // A link may lead to a folder. If it does not, the file it names is opened.
      try {
        const result = await call<Listing>("files.list", { id: session, path: entry.path });
        setListing(result);
        setSelected(new Set());
        return;
      } catch (e) {
        if (entry.kind === "dir") return attempt(() => Promise.reject(e));
      }
    }
    const file = await attempt(() => call<Omit<OpenFile, "path">>("files.read", { id: session, path: entry.path }));
    if (file) setEditing({ path: entry.path, ...file });
  };
  const download = async (items: FileEntry[]) => {
    const target = await pickFolder("Download to");
    if (target)
      await copyFiles(
        side,
        items.map((e) => e.path),
        null,
        target,
      );
  };
  const across = (items: FileEntry[]) => {
    const to = other && panels.get(other.id);
    if (to && items.length)
      void copyFiles(
        side,
        items.map((e) => e.path),
        to.side,
        to.folder(),
      );
  };
  const rename = async (entry: FileEntry) => {
    const name = await ask({
      title: `Rename ${entry.name}`,
      confirm: "Rename",
      input: { label: "New name", value: entry.name },
    });
    if (name && name !== entry.name) await change("files.rename", { path: entry.path, name });
  };
  const permissions = async (entry: FileEntry) => {
    const value = ((entry.mode ?? 0o644) & 0o7777).toString(8).padStart(3, "0");
    const text = await ask({
      title: `Permissions of ${entry.name}`,
      confirm: "Change",
      input: { label: "Octal mode, for example 644", value },
    });
    if (text === null) return;
    if (!/^[0-7]{3,4}$/.test(text)) return toast("Enter three or four digits from 0 to 7.", "bad");
    await change("files.chmod", { path: entry.path, mode: Number.parseInt(text, 8) });
  };
  const remove = async (items: FileEntry[]) => {
    const title = items.length === 1 ? `Delete ${items[0].name}?` : `Delete ${items.length} items?`;
    const message = here
      ? "It goes to the trash of this computer."
      : "This happens on the server and cannot be undone. Folders go with everything inside.";
    if ((await ask({ title, message, confirm: "Delete", danger: true })) !== null)
      await change("files.remove", { paths: items.map((e) => e.path) });
  };
  const newFolder = async () => {
    const name = await ask({ title: "New folder", confirm: "Create", input: { label: "Name", value: "" } });
    if (name) await change("files.mkdir", { dir: path, name });
  };

  const select = (entry: FileEntry, e: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }) => {
    if (e.shiftKey && anchor.current) {
      const [a, b] = [shown.findIndex((x) => x.path === anchor.current), shown.indexOf(entry)].sort((x, y) => x - y);
      setSelected(new Set(shown.slice(Math.max(0, a), b + 1).map((x) => x.path)));
      return;
    }
    anchor.current = entry.path;
    if (e.metaKey || e.ctrlKey) {
      const next = new Set(selected);
      if (!next.delete(entry.path)) next.add(entry.path);
      setSelected(next);
    } else setSelected(new Set([entry.path]));
  };

  const drag = (e: React.PointerEvent, entry: FileEntry) => {
    if (e.shiftKey || e.metaKey || e.ctrlKey) return;
    const items = selected.has(entry.path) ? picked : [entry];
    const paths = items.map((x) => x.path);
    let target: { panel: FilePanel; x: number; y: number } | null = null;
    startDrag(e, {
      label: items.length === 1 ? entry.name : `${items.length} items`,
      onMove(x, y) {
        const area = under(x, y, "files")?.dataset.files ?? "";
        const panel = panels.get(area);
        // In its own list, something can only go into another folder.
        const folder = folderAt(x, y);
        const useful = area !== id || (folder !== undefined && !paths.includes(folder));
        target = panel && useful ? { panel, x, y } : null;
        dragOver(target && area);
      },
      onDrop() {
        if (!target) return;
        const { panel, x, y } = target;
        // Within one list it moves, as in every file manager.
        if (panel === panels.get(id)) void copyFiles(side, paths, side, folderAt(x, y) ?? path, true);
        else panel.take(side, paths, x, y);
      },
      onEnd: () => dragOver(null),
    });
  };

  const menu = (e: React.MouseEvent, entry: FileEntry) => {
    const items = selected.has(entry.path) ? picked : [entry];
    if (!selected.has(entry.path)) select(entry, PLAIN);
    const one = items.length === 1;
    const paths = items.map((x) => x.path);
    openMenu(e, [
      one && {
        label: entry.kind === "dir" ? "Open" : "Edit",
        icon: <SquarePen size={14} />,
        run: () => void openEntry(entry),
      },
      one &&
        !here &&
        entry.kind !== "dir" && {
          label: "Edit in my own editor",
          icon: <SquareArrowOutUpRight size={14} />,
          run: () => void attempt(() => call("files.edit", { id: sessionOf(side), path: entry.path })),
        },
      !!other && {
        label: here ? "Copy to the server" : "Copy to this computer",
        icon: other?.toward === "right" ? <ArrowRightToLine size={14} /> : <ArrowLeftToLine size={14} />,
        run: () => across(items),
      },
      !here && { label: "Download to…", icon: <Download size={14} />, run: () => void download(items) },
      null,
      { label: "Cut", icon: <Scissors size={14} />, run: () => clipIt(true, items) },
      { label: "Copy", icon: <Copy size={14} />, run: () => clipIt(false, items) },
      !here && {
        label: "Copy for other programs",
        run: () => void attempt(() => call("files.take", { id: sessionOf(side), paths })),
      },
      {
        label: one && entry.kind === "dir" ? "Paste into this folder" : "Paste",
        icon: <ClipboardPaste size={14} />,
        run: () => paste(one && entry.kind === "dir" ? entry.path : undefined),
      },
      { label: one ? "Copy the path" : "Copy the paths", run: () => void copyText(paths.join("\n")) },
      null,
      one && { label: "Rename…", icon: <TextCursorInput size={14} />, run: () => void rename(entry) },
      one &&
        entry.mode !== null && {
          label: "Permissions…",
          icon: <ShieldCheck size={14} />,
          run: () => void permissions(entry),
        },
      null,
      { label: "Delete…", icon: <Trash2 size={14} />, danger: true, run: () => void remove(items) },
    ]);
  };
  const folderMenu = (e: React.MouseEvent) =>
    openMenu(e, [
      { label: "Paste", icon: <ClipboardPaste size={14} />, run: () => paste() },
      { label: "New folder…", icon: <FolderPlus size={14} />, run: () => void newFolder() },
      { label: "Copy the path of this folder", icon: <Copy size={14} />, run: () => void copyText(path) },
      { label: "Reload", icon: <RefreshCw size={14} />, run: () => void load(path) },
    ]);

  const heading = (key: Sort["key"], label: string, className = "") => (
    <th className={className} aria-sort={sort.key === key ? (sort.down ? "descending" : "ascending") : undefined}>
      <button type="button" onClick={() => setSort({ key, down: sort.key === key && !sort.down })}>
        {label}
        {sort.key === key ? (sort.down ? " ↓" : " ↑") : ""}
      </button>
    </th>
  );
  const up = () => listing?.parent && void load(listing.parent);

  return (
    <div className={`file-pane ${hovered ? "drop" : ""}`} data-files={id}>
      <div className="bar">
        <IconButton label="Parent folder" onClick={up} disabled={!listing?.parent}>
          <ArrowUp size={15} />
        </IconButton>
        <IconButton label="Reload" onClick={() => load(path)}>
          <RefreshCw size={14} />
        </IconButton>
        {title && <span className="side ellipsis">{title}</span>}
        <div className="crumbs grow">
          {crumbsOf(path || "/").map((c, i) => (
            <span key={c.path}>
              {i > 1 && <span className="faint">/</span>}
              <button type="button" onClick={() => load(c.path)}>
                {c.name}
              </button>
            </span>
          ))}
        </div>
        <IconButton label={hidden ? "Hide dotfiles" : "Show dotfiles"} on={hidden} onClick={() => setHidden(!hidden)}>
          {hidden ? <Eye size={15} /> : <EyeOff size={15} />}
        </IconButton>
        <IconButton
          label="Go to path"
          onClick={async () => {
            const to = await ask({ title: "Go to path", confirm: "Go", input: { label: "Path", value: path } });
            if (to) await load(to);
          }}
        >
          <Pencil size={14} />
        </IconButton>
        <IconButton label="New folder" onClick={newFolder}>
          <FolderPlus size={15} />
        </IconButton>
        {other ? (
          <IconButton
            label={here ? "Copy the selection to the server" : "Copy the selection to this computer"}
            disabled={!picked.length}
            onClick={() => across(picked)}
          >
            {other.toward === "right" ? <ArrowRightToLine size={15} /> : <ArrowLeftToLine size={15} />}
          </IconButton>
        ) : (
          <>
            <IconButton label="Download the selection" disabled={!picked.length} onClick={() => download(picked)}>
              <Download size={15} />
            </IconButton>
            <Button
              onClick={async () => {
                const files = await pickFiles("Upload");
                if (files.length) await copyFiles(null, files, side, path);
              }}
            >
              <Upload size={14} />
              Upload
            </Button>
          </>
        )}
        {tools}
      </div>
      <div
        ref={list}
        className="file-list"
        tabIndex={0}
        aria-label={here ? "Files of this computer" : "Files"}
        onContextMenu={(e) => {
          if (!(e.target as HTMLElement).closest("tbody, thead")) folderMenu(e);
        }}
        onClick={(e) => {
          if (e.target === e.currentTarget) setSelected(new Set());
        }}
        onKeyDown={(e) => {
          const held = e.metaKey || e.ctrlKey;
          const at = shown.findIndex((x) => x.path === picked.at(-1)?.path);
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            const next = shown[Math.max(0, Math.min(shown.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)))];
            if (next) {
              select(next, PLAIN);
              list.current
                ?.querySelector(`[data-row="${CSS.escape(next.path)}"]`)
                ?.scrollIntoView({ block: "nearest" });
            }
          } else if (e.key === "Enter" && picked.length === 1) void openEntry(picked[0]);
          else if (e.key === "F2" && picked.length === 1) void rename(picked[0]);
          else if (e.key === "F5") void load(path);
          else if (e.key === "Backspace" && !e.metaKey) up();
          else if ((e.key === "Delete" || (e.key === "Backspace" && e.metaKey)) && picked.length) void remove(picked);
          else if (held && !e.shiftKey && e.key === "a") setSelected(new Set(shown.map((x) => x.path)));
          else if (held && !e.shiftKey && e.key === "c") clipIt(false);
          else if (held && !e.shiftKey && e.key === "x") clipIt(true);
          else if (held && !e.shiftKey && e.key === "v") paste();
          else return;
          e.preventDefault();
        }}
      >
        <table className="table">
          <thead>
            <tr>
              {heading("name", "Name")}
              {heading("size", "Size", "num")}
              {heading("modified", "Changed")}
              {!other && (
                <>
                  <th>Mode</th>
                  <th>Owner</th>
                </>
              )}
            </tr>
          </thead>
          <tbody>
            {shown.map((entry) => (
              <tr
                key={entry.path}
                data-row={entry.path}
                data-folder={entry.kind === "dir" ? entry.path : undefined}
                className={`pick ${selected.has(entry.path) ? "selected" : ""} ${clip?.includes(entry.path) ? "cut" : ""}`}
                onClick={(e) => select(entry, e)}
                onDoubleClick={() => openEntry(entry)}
                onPointerDown={(e) => drag(e, entry)}
                onContextMenu={(e) => menu(e, entry)}
              >
                <td>
                  <span className={`file-name ${entry.kind === "dir" ? "dir" : ""}`}>
                    {entry.kind === "dir" ? (
                      <Folder size={15} />
                    ) : entry.kind === "link" ? (
                      <FileSymlink size={15} />
                    ) : (
                      <File size={15} />
                    )}
                    <span className="ellipsis">{entry.name}</span>
                  </span>
                </td>
                <td className="num muted">{entry.kind === "file" ? bytes(entry.size) : ""}</td>
                <td className="muted nowrap">{entry.modified ? when(entry.modified) : ""}</td>
                {!other && (
                  <>
                    <td className="mono faint">{entry.mode === null ? "" : modeText(entry.mode)}</td>
                    <td className="faint">{entry.owner}</td>
                  </>
                )}
              </tr>
            ))}
          </tbody>
        </table>
        {listing && !shown.length && (
          <div className="empty">{listing.entries.length ? "Only dotfiles in here." : "This folder is empty."}</div>
        )}
      </div>
      {editing && (
        <TextEditor
          file={editing}
          onClose={() => {
            setEditing(null);
            void load(path);
          }}
          onSave={async (text, modified) => {
            const { path } = editing;
            const saved = await attempt(() =>
              call<{ modified: number | null }>("files.write", { id: sessionOf(side), path, text, modified }),
            );
            if (saved) toast(here ? "Saved." : "Saved on the server.", "ok");
            return saved?.modified;
          }}
        />
      )}
    </div>
  );
}
