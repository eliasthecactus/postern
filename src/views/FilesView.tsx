import {
  ArrowUp,
  Download,
  File,
  FileSymlink,
  Folder,
  FolderPlus,
  Pencil,
  RefreshCw,
  ShieldCheck,
  SquarePen,
  TextCursorInput,
  Trash2,
  Upload,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { bytes, modeText, when } from "../lib/format";
import { onFileDrop, pickFiles, pickFolder } from "../lib/platform";
import { ask, attempt, copyText, getStore, handles, toast, useStore, type View } from "../lib/store";
import type { FileEntry } from "../lib/types";
import { Button, IconButton, Modal } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { useSession } from "./useSession";

type Sort = { key: "name" | "size" | "modified"; down: boolean };

export function parentOf(path: string): string {
  return path.replace(/\/+$/, "").replace(/\/[^/]*$/, "") || "/";
}

export function FilesView({ view, visible }: { view: View; visible: boolean }) {
  const { session } = useSession(view, { request: () => (view.node.protocol === "sftp" ? {} : { view: "sftp" }) });
  const [path, setPath] = useState("");
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [sort, setSort] = useState<Sort>({ key: "name", down: false });
  const [hidden, setHidden] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [editing, setEditing] = useState<{ path: string; text: string; modified: number | null } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const anchor = useRef<string | null>(null);

  const load = useCallback(
    async (target: string) => {
      const id = session();
      if (!id) return;
      const result = await attempt(() =>
        call<{ path: string; entries: FileEntry[] }>("sftp.list", { id, path: target }),
      );
      if (!result) return;
      setPath(result.path);
      setEntries(result.entries);
      setSelected((old) => new Set(result.entries.map((e) => e.path).filter((p) => old.has(p))));
    },
    [session],
  );

  const current = useRef(path);
  current.current = path;
  useEffect(() => {
    if (view.state === "connected" && view.session) void load(current.current);
  }, [view.state, view.session, load]);

  // An upload that has finished shows up in the list.
  const uploads = useStore(
    (s) =>
      s.transfers.filter((t) => t.sessionId === view.session && t.direction === "upload" && t.state !== "running")
        .length,
  );
  useEffect(() => {
    if (uploads && current.current) void load(current.current);
  }, [uploads, load]);

  const run = (method: string, params: object) =>
    attempt(async () => (await call(method, { id: session(), ...params }), true));
  const change = async (method: string, params: object) => {
    await run(method, params);
    await load(path);
  };
  const upload = useCallback(
    async (sources: string[]) => {
      if (sources.length) await attempt(() => call("sftp.upload", { id: session(), sources, target: current.current }));
    },
    [session],
  );

  useEffect(() => {
    handles.set(view.id, { focus: () => list.current?.focus() });
    return () => void handles.delete(view.id);
  }, [view.id]);
  useEffect(() => {
    if (!visible) return;
    return onFileDrop((e) => {
      if (e.type !== "drop") return setDropping(e.type === "over");
      setDropping(false);
      const area = root.current?.getBoundingClientRect();
      if (area && e.x >= area.left && e.x < area.right && e.y >= area.top && e.y < area.bottom) void upload(e.paths);
    });
  }, [visible, upload]);

  const shown = useMemo(() => {
    const visibleEntries = (entries ?? []).filter((e) => hidden || !e.name.startsWith("."));
    const compare = (a: FileEntry, b: FileEntry) =>
      sort.key === "name"
        ? a.name.localeCompare(b.name, undefined, { numeric: true })
        : (a[sort.key] ?? 0) - (b[sort.key] ?? 0);
    return visibleEntries.sort(
      (a, b) => Number(b.kind === "dir") - Number(a.kind === "dir") || (sort.down ? compare(b, a) : compare(a, b)),
    );
  }, [entries, hidden, sort]);
  const picked = shown.filter((e) => selected.has(e.path));

  const openEntry = async (entry: FileEntry) => {
    if (entry.kind === "dir" || entry.kind === "link") {
      // A link may lead to a folder. If it does not, the file it names is opened.
      const id = session();
      try {
        const result = await call<{ path: string; entries: FileEntry[] }>("sftp.list", { id, path: entry.path });
        setPath(result.path);
        setEntries(result.entries);
        setSelected(new Set());
        return;
      } catch (e) {
        if (entry.kind === "dir") return attempt(() => Promise.reject(e));
      }
    }
    const file = await attempt(() =>
      call<{ text: string; modified: number | null }>("sftp.read", { id: session(), path: entry.path }),
    );
    if (file) setEditing({ path: entry.path, ...file });
  };
  const download = async (items: FileEntry[]) => {
    const target = await pickFolder("Download to");
    if (!target) return;
    await attempt(() => call("sftp.download", { id: session(), sources: items.map((e) => e.path), target }));
  };
  const rename = async (entry: FileEntry) => {
    const name = await ask({
      title: `Rename ${entry.name}`,
      confirm: "Rename",
      input: { label: "New name", value: entry.name },
    });
    if (!name || name === entry.name) return;
    if (name.includes("/")) return toast("A name cannot contain a slash.", "bad");
    await change("sftp.rename", { from: entry.path, to: `${path.replace(/\/$/, "")}/${name}` });
  };
  const permissions = async (entry: FileEntry) => {
    const value = (entry.mode ?? 0o644).toString(8).padStart(3, "0");
    const text = await ask({
      title: `Permissions of ${entry.name}`,
      confirm: "Change",
      input: { label: "Octal mode, for example 644", value },
    });
    if (text === null) return;
    if (!/^[0-7]{3,4}$/.test(text)) return toast("Enter three or four digits from 0 to 7.", "bad");
    await change("sftp.chmod", { path: entry.path, mode: Number.parseInt(text, 8) });
  };
  const remove = async (items: FileEntry[]) => {
    const title = items.length === 1 ? `Delete ${items[0].name}?` : `Delete ${items.length} items?`;
    const answer = await ask({
      title,
      message: "This happens on the server and cannot be undone. Folders go with everything inside.",
      confirm: "Delete",
      danger: true,
    });
    if (answer !== null) await change("sftp.remove", { paths: items.map((e) => e.path) });
  };
  const newFolder = async () => {
    const name = await ask({ title: "New folder", confirm: "Create", input: { label: "Name", value: "" } });
    if (name) await change("sftp.mkdir", { path: `${path.replace(/\/$/, "")}/${name}` });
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

  const menu = (e: React.MouseEvent, entry: FileEntry) => {
    const items = selected.has(entry.path) ? picked : [entry];
    if (!selected.has(entry.path)) select(entry, { metaKey: false, ctrlKey: false, shiftKey: false });
    const one = items.length === 1;
    openMenu(e, [
      one && {
        label: entry.kind === "dir" ? "Open" : "Edit",
        icon: <SquarePen size={14} />,
        run: () => void openEntry(entry),
      },
      { label: "Download…", icon: <Download size={14} />, run: () => void download(items) },
      null,
      one && { label: "Rename…", icon: <TextCursorInput size={14} />, run: () => void rename(entry) },
      one && { label: "Permissions…", icon: <ShieldCheck size={14} />, run: () => void permissions(entry) },
      { label: "Copy path", run: () => void copyText(items.map((x) => x.path).join("\n")) },
      null,
      { label: "Delete…", icon: <Trash2 size={14} />, danger: true, run: () => void remove(items) },
    ]);
  };

  const heading = (key: Sort["key"], label: string, className = "") => (
    <th className={className} aria-sort={sort.key === key ? (sort.down ? "descending" : "ascending") : undefined}>
      <button type="button" onClick={() => setSort({ key, down: sort.key === key && !sort.down })}>
        {label}
        {sort.key === key ? (sort.down ? " ↓" : " ↑") : ""}
      </button>
    </th>
  );
  const crumbs = path.split("/").filter(Boolean);

  return (
    <div ref={root} className={`files ${dropping ? "drop" : ""}`}>
      <div className="bar">
        <IconButton label="Parent folder" onClick={() => load(parentOf(path))} disabled={path === "/" || !path}>
          <ArrowUp size={15} />
        </IconButton>
        <IconButton label="Reload" onClick={() => load(path)}>
          <RefreshCw size={14} />
        </IconButton>
        <div className="crumbs grow">
          <button type="button" onClick={() => load("/")}>
            /
          </button>
          {crumbs.map((name, i) => (
            <span key={`${i}${name}`}>
              {i > 0 && <span className="faint">/</span>}
              <button type="button" onClick={() => load(`/${crumbs.slice(0, i + 1).join("/")}`)}>
                {name}
              </button>
            </span>
          ))}
        </div>
        <Button tone="quiet" onClick={() => setHidden(!hidden)}>
          {hidden ? "Hide dotfiles" : "Show dotfiles"}
        </Button>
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
        <IconButton label="Download the selection" disabled={!picked.length} onClick={() => download(picked)}>
          <Download size={15} />
        </IconButton>
        <Button onClick={async () => upload(await pickFiles("Upload"))}>
          <Upload size={14} />
          Upload
        </Button>
      </div>
      <div
        ref={list}
        className="file-list"
        tabIndex={0}
        aria-label="Files"
        onKeyDown={(e) => {
          const at = shown.findIndex((x) => x.path === picked.at(-1)?.path);
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            const next = shown[Math.max(0, Math.min(shown.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)))];
            if (next) select(next, { metaKey: false, ctrlKey: false, shiftKey: false });
          } else if (e.key === "Enter" && picked.length === 1) void openEntry(picked[0]);
          else if (e.key === "Backspace" && !e.metaKey) void load(parentOf(path));
          else if (e.key === "Delete" && picked.length) void remove(picked);
          else if (e.key === "a" && (e.metaKey || e.ctrlKey)) setSelected(new Set(shown.map((x) => x.path)));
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
              <th>Mode</th>
              <th>Owner</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((entry) => (
              <tr
                key={entry.path}
                className={`pick ${selected.has(entry.path) ? "selected" : ""}`}
                onClick={(e) => select(entry, e)}
                onDoubleClick={() => openEntry(entry)}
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
                <td className="muted">{entry.modified ? when(entry.modified) : ""}</td>
                <td className="mono faint">{entry.mode === null ? "" : modeText(entry.mode)}</td>
                <td className="faint">{entry.owner}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {entries && !shown.length && (
          <div className="empty">{entries.length ? "Only dotfiles in here." : "This folder is empty."}</div>
        )}
      </div>
      {editing && (
        <TextEditor
          file={editing}
          onClose={() => {
            setEditing(null);
            if (getStore().views[view.id]) void load(path);
          }}
          onSave={async (text, modified) => {
            const saved = await attempt(() =>
              call<{ modified: number | null }>("sftp.write", { id: session(), path: editing.path, text, modified }),
            );
            if (saved) toast("Saved on the server.", "ok");
            return saved?.modified;
          }}
        />
      )}
    </div>
  );
}

type EditorProps = {
  file: { path: string; text: string; modified: number | null };
  onSave: (text: string, modified: number | null) => Promise<number | null | undefined>;
  onClose: () => void;
};
function TextEditor({ file, onSave, onClose }: EditorProps) {
  const [text, setText] = useState(file.text);
  const [saved, setSaved] = useState({ text: file.text, modified: file.modified });
  const dirty = text !== saved.text;
  const save = async () => {
    const modified = await onSave(text, saved.modified);
    if (modified !== undefined) setSaved({ text, modified });
  };
  const close = async () => {
    if (dirty && (await ask({ title: "Discard your changes?", confirm: "Discard", danger: true })) === null) return;
    onClose();
  };
  return (
    <Modal label={`Edit ${file.path}`} onClose={close}>
      <div className="editor" style={{ width: 860 }}>
        <div className="head">
          <h2 className="grow ellipsis mono">{file.path}</h2>
          {dirty && <span className="muted">Changed</span>}
        </div>
        <textarea
          className="textarea mono grow"
          style={{ border: 0, borderRadius: 0, resize: "none", padding: "12px 18px" }}
          aria-label="File contents"
          autoFocus
          spellCheck={false}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "s") {
              e.preventDefault();
              void save();
            }
          }}
        />
        <div className="actions">
          <span className="grow" />
          <Button onClick={close}>Close</Button>
          <Button tone="primary" disabled={!dirty} onClick={save}>
            Save
          </Button>
        </div>
      </div>
    </Modal>
  );
}
