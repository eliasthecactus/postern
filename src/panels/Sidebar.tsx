import {
  ArrowUpCircle,
  ChevronRight,
  ClipboardList,
  ClipboardPaste,
  CloudAlert,
  CloudOff,
  Copy,
  CopyPlus,
  ExternalLink,
  Folder,
  FolderOpen,
  FolderPlus,
  FolderTree,
  KeyRound,
  Lock,
  LogOut,
  MonitorPlay,
  PanelLeftClose,
  PanelRight,
  Pencil,
  Play,
  Plus,
  Power,
  RefreshCw,
  ScrollText,
  Search,
  ServerCog,
  Settings,
  SquareChevronRight,
  SquarePen,
  Star,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { keyHint } from "../lib/keys";
import { CONSOLES, PLATFORMS, targetOf } from "../lib/model";
import { isShareRoot, mayEdit } from "../lib/shares";
import {
  attempt,
  copyLogin,
  copyNodes,
  copyText,
  createNode,
  createPlatform,
  currentFolder,
  edit,
  getStore,
  lock,
  moveNodes,
  open,
  openConsole,
  pasteNodes,
  patchSettings,
  platformOf,
  refreshPlatform,
  removeNodes,
  saveItem,
  setStore,
  switchPower,
  toast,
  ui,
  useStore,
  useUi,
} from "../lib/store";
import { descendants, orderAt, type Row, visibleRows } from "../lib/tree";
import type { Node, PlatformKind, ShareState as State } from "../lib/types";
import { useUpdate } from "../lib/update";
import { startDrag, under } from "../ui/drag";
import { Arch, Button, type Glow, IconButton, Modal } from "../ui/kit";
import { type MenuItem, openMenu } from "../ui/menu";
import { sessionDrag } from "./drop";
import { KeepVault } from "./LockScreen";
import { Secrets } from "./Secrets";

const inPane = (tag: string) => !["INPUT", "TEXTAREA"].includes(tag);

export function openAll(nodes: Node[]) {
  for (const node of nodes) open(node);
}

export const platformMenu = (parent: string | null = null): MenuItem[] =>
  (Object.keys(PLATFORMS) as PlatformKind[]).map((kind) => ({
    label: `${PLATFORMS[kind].label}…`,
    icon: <ServerCog size={14} />,
    run: () => createPlatform(kind, parent),
  }));

/** The entries among them that a command can run on. */
const runnable = (nodes: Node[]) =>
  nodes.filter((n) => n.kind === "connection" && (n.protocol === "ssh" || n.protocol === "sftp"));

const runMenu = (nodes: Node[]): MenuItem =>
  runnable(nodes).length > 0 && {
    label: "Run a command…",
    icon: <SquareChevronRight size={14} />,
    run: () => setStore({ runner: { ids: runnable(nodes).map((n) => n.id), body: "" } }),
  };

const copyMenu = (ids: string[], shown = false): MenuItem => ({
  label: "Copy",
  icon: <Copy size={14} />,
  hint: shown ? keyHint("C") : undefined,
  run: () => void copyNodes(ids),
});

/** Programs of the clouds that bring a shell of their own. */
const SHELLS: Partial<Record<PlatformKind, string>> = {
  aws: "Open a shell with Session Manager",
  azure: "Open a shell with az ssh",
  gcloud: "Open a shell with gcloud",
};

/** The other ways to reach a machine of a platform, and its power switches. */
function machineMenu(node: Node): MenuItem[] {
  const kind = platformOf(node)?.kind;
  if (!node.remote || !kind || kind === "guacamole") return [];
  const vm = node.remote.kind === "vm";
  const container = kind === "docker" || kind === "kubernetes";
  const power = getStore().power[node.id];
  const via = (protocol: "ssh" | "rdp" | "proxmox" | "container" | "hyperv", label: string): MenuItem =>
    node.protocol !== protocol && { label, run: () => void open(node, { protocol }) };
  const flip = (action: Parameters<typeof switchPower>[1], label: string, danger = false): MenuItem => ({
    label,
    danger,
    icon: action === "start" ? <Play size={14} /> : action === "reboot" ? <RefreshCw size={14} /> : <Power size={14} />,
    run: () => void switchPower(node, action),
  });
  const shell = SHELLS[kind];
  return [
    null,
    !container && via("ssh", "Connect with SSH"),
    vm && via("rdp", "Connect with RDP"),
    !!shell && via("container", shell),
    container && {
      label: "Follow its output",
      icon: <ScrollText size={14} />,
      run: () => void open(node, { view: "logs" }),
    },
    kind === "hyperv" && via("hyperv", "Open the console"),
    kind === "hyperv" && {
      label: "Open an enhanced session",
      run: () => void open(node, { protocol: "hyperv", view: "enhanced" }),
    },
    ...(kind === "proxmox"
      ? [
          via("proxmox", "Open the console"),
          vm && { label: "Open the serial console", run: () => void open(node, { protocol: "proxmox", view: "text" }) },
        ]
      : []),
    ...(kind === "vsphere"
      ? [
          {
            label: "Open the console in the browser",
            icon: <ExternalLink size={14} />,
            run: () => void openConsole(node, true),
          },
          {
            label: "Open in VMware Remote Console",
            icon: <MonitorPlay size={14} />,
            run: () => void openConsole(node, false),
          },
        ]
      : []),
    ...(node.remote.kind === "node" || kind === "kubernetes"
      ? []
      : [
          null,
          power !== "on" && flip("start", power === "suspended" ? "Resume" : "Start"),
          power !== "off" && flip("shutdown", "Shut down"),
          power !== "off" && flip("reboot", "Restart"),
          power === "on" && (vm || kind === "docker") && flip("suspend", vm ? "Suspend" : "Pause"),
          power !== "off" && flip("stop", "Stop at once…", true),
        ]),
  ];
}

export function nodeMenu(node: Node, selected: Node[]): MenuItem[] {
  const many = selected.length > 1;
  const inside =
    node.kind === "folder"
      ? descendants(getStore().doc?.nodes ?? [], node.id).filter((n) => n.kind === "connection")
      : [];
  const doc = getStore().doc;
  const editable = !!doc && mayEdit(doc, node.share);
  const hosts = many ? selected.filter((n) => n.kind === "connection") : inside;
  const ssh = node.protocol === "ssh";
  if (many) {
    return [
      {
        label: `Connect to ${hosts.length}`,
        icon: <Play size={14} />,
        disabled: !hosts.length,
        run: () => openAll(hosts),
      },
      runMenu(selected),
      null,
      {
        label: "Edit together…",
        icon: <SquarePen size={14} />,
        run: () => setStore({ bulk: selected.map((n) => n.id) }),
      },
      copyMenu(
        selected.map((n) => n.id),
        true,
      ),
      null,
      {
        label: "Delete…",
        icon: <Trash2 size={14} />,
        danger: true,
        run: () => void removeNodes(selected.map((n) => n.id)),
      },
    ];
  }
  if (node.kind === "folder") {
    return [
      !!node.platform && {
        label: "Refresh",
        icon: <RefreshCw size={14} />,
        run: () => void refreshPlatform(node.id),
      },
      {
        label: `Connect to all (${inside.length})`,
        icon: <Play size={14} />,
        disabled: !inside.length,
        run: () => openAll(inside),
      },
      runMenu(inside),
      null,
      isShareRoot(node) && {
        label: "Members and invites…",
        icon: <Users size={14} />,
        run: () => setStore({ section: "shares" }),
      },
      !node.share &&
        !node.remote && {
          label: "Share this folder…",
          icon: <Users size={14} />,
          run: () => setStore({ sharing: { folder: node } }),
        },
      null,
      editable && { label: "New connection…", icon: <Plus size={14} />, run: () => createNode("connection", node.id) },
      editable && { label: "New folder…", icon: <FolderPlus size={14} />, run: () => createNode("folder", node.id) },
      null,
      !node.platform && !node.remote && !isShareRoot(node) && copyMenu([node.id], true),
      editable &&
        !node.platform &&
        !node.remote && {
          label: "Paste",
          icon: <ClipboardPaste size={14} />,
          hint: keyHint("V"),
          run: () => void pasteNodes(node.id),
        },
      null,
      { label: "Edit…", icon: <Pencil size={14} />, run: () => edit(node) },
      !node.remote &&
        !isShareRoot(node) &&
        editable && {
          label: "Delete…",
          icon: <Trash2 size={14} />,
          danger: true,
          run: () => void removeNodes([node.id]),
        },
    ];
  }
  const external = node.protocol === "web" || node.protocol === "app" || node.rdp.external;
  return [
    {
      label: external ? "Open" : "Connect",
      icon: external ? <ExternalLink size={14} /> : <Play size={14} />,
      run: () => open(node),
    },
    ssh && { label: "Browse files", icon: <FolderTree size={14} />, run: () => open(node, { view: "sftp" }) },
    runMenu([node]),
    ssh && node.ssh.forwards.length > 0 && { label: "Open tunnels only", run: () => open(node, { view: "tunnel" }) },
    !external &&
      getStore().active !== null && {
        label: "Open in a split",
        icon: <PanelRight size={14} />,
        run: () => open(node, { side: "right" }),
      },
    ...machineMenu(node),
    null,
    { label: "Copy password", icon: <KeyRound size={14} />, run: () => void copyLogin(node.id, "password") },
    { label: "Copy user name", run: () => void copyLogin(node.id, "username") },
    { label: "Copy one-time code", run: () => void copyLogin(node.id, "totp") },
    !!targetOf(node) && { label: "Copy address", icon: <Copy size={14} />, run: () => void copyText(targetOf(node)) },
    !!node.mac && {
      label: "Wake up",
      icon: <Power size={14} />,
      run: async () => {
        if (await attempt(async () => (await call("net.wake", { id: node.id }), true)))
          toast("Wake-on-LAN packet sent.", "ok");
      },
    },
    null,
    {
      label: node.favorite ? "Remove from favourites" : "Add to favourites",
      icon: <Star size={14} />,
      run: () => void attempt(() => saveItem("nodes", { ...node, favorite: !node.favorite })),
    },
    !CONSOLES.includes(node.protocol) && copyMenu([node.id], true),
    editable &&
      !CONSOLES.includes(node.protocol) && {
        label: "Duplicate",
        icon: <CopyPlus size={14} />,
        run: () => void attempt(() => call("node.duplicate", { id: node.id })),
      },
    { label: "Edit…", icon: <Pencil size={14} />, run: () => edit(node) },
    !node.remote &&
      editable && {
        label: "Delete…",
        icon: <Trash2 size={14} />,
        danger: true,
        run: () => void removeNodes([node.id]),
      },
  ];
}

const POWER = { on: "Running", off: "Switched off", suspended: "Suspended" };

type Drop = { id: string | null; where: "before" | "after" | "in" };

export function Sidebar() {
  const doc = useStore((s) => s.doc);
  const filter = useStore((s) => s.filter);
  const selection = useStore((s) => s.selection);
  const views = useStore((s) => s.views);
  const reach = useStore((s) => s.reach);
  const power = useStore((s) => s.power);
  const asking = useStore((s) => s.asking);
  const shares = useStore((s) => s.shares);
  const settings = useUi();
  const update = useUpdate((s) => s.found);
  const temporary = useStore((s) => !!s.status?.temporary);
  const [keeping, setKeeping] = useState(false);
  const [drop, setDrop] = useState<Drop | null>(null);
  const tree = useRef<HTMLDivElement>(null);
  const nodes = doc?.nodes ?? [];
  const collapsed = useMemo(() => new Set(settings.collapsed), [settings.collapsed]);
  const rows = useMemo(() => visibleRows(nodes, collapsed, filter), [nodes, collapsed, filter]);

  // The brightest state of all sessions that belong to a connection.
  const glow = useMemo(() => {
    const map = new Map<string, Glow>();
    for (const v of Object.values(views)) {
      if (!v.nodeId) continue;
      if (v.state === "connected") map.set(v.nodeId, "lit");
      else if (v.state === "connecting" && map.get(v.nodeId) !== "lit") map.set(v.nodeId, "busy");
    }
    return map;
  }, [views]);

  const toggle = (id: string) => {
    const list = ui().collapsed;
    void patchSettings({ ui: { collapsed: list.includes(id) ? list.filter((x) => x !== id) : [...list, id] } });
  };
  const select = (id: string, e?: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }) => {
    const last = selection.at(-1);
    if (e?.shiftKey && last) {
      const [a, b] = [rows.findIndex((r) => r.node.id === last), rows.findIndex((r) => r.node.id === id)].sort(
        (x, y) => x - y,
      );
      const range = rows
        .slice(Math.max(0, a), b + 1)
        .map((r) => r.node.id)
        .filter((x) => x !== last);
      setStore({ selection: [...range, last] });
    } else if (e?.metaKey || e?.ctrlKey) {
      setStore({ selection: selection.includes(id) ? selection.filter((x) => x !== id) : [...selection, id] });
    } else setStore({ selection: [id] });
  };
  const act = (row: Row) => (row.node.kind === "folder" ? toggle(row.node.id) : open(row.node));

  const drag = (e: React.PointerEvent, row: Row) => {
    // A filtered tree shows no order to change, but a connection can still go to the sessions.
    const { node } = row;
    const session = node.kind === "connection" && !["web", "app"].includes(node.protocol) && sessionDrag({ node });
    if (filter && !session) return;
    const moving = new Set(selection.includes(row.node.id) ? selection : [row.node.id]);
    const blocked = new Set([...moving].flatMap((id) => [id, ...descendants(nodes, id).map((n) => n.id)]));
    let current: Drop | null = null;
    startDrag(e, {
      label: moving.size > 1 ? `${moving.size} entries` : row.node.name,
      onMove(x, y) {
        if ((session ? session.move(x, y) : false) || filter) {
          current = null;
          setDrop(null);
          return;
        }
        const target = under(x, y, "node");
        const node = nodes.find((n) => n.id === target?.dataset.node);
        if (!target || !node) current = under(x, y, "tree") ? { id: null, where: "in" } : null;
        else if (blocked.has(node.id)) current = null;
        else {
          const box = target.getBoundingClientRect();
          const part = (y - box.top) / box.height;
          const into = node.kind === "folder" && part > 0.25 && (part < 0.75 || !collapsed.has(node.id));
          current = { id: node.id, where: into ? "in" : part < 0.5 ? "before" : "after" };
        }
        setDrop(current);
      },
      onDrop() {
        if (session) session.drop();
        if (!current) return;
        const target = nodes.find((n) => n.id === current?.id);
        const parent = current.where === "in" ? current.id : (target?.parent ?? null);
        const order = orderAt(
          nodes,
          parent,
          current.where === "in" ? null : current.id,
          current.where === "after",
          moving,
        );
        void moveNodes([...moving], parent, order);
      },
      onEnd() {
        if (session) session.end();
        setDrop(null);
      },
    });
  };

  const onKey = (e: React.KeyboardEvent) => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
      if (e.key === "c" && selection.length) void copyNodes(selection);
      else if (e.key === "v") void pasteNodes(currentFolder());
      else if (e.key === "a") setStore({ selection: rows.map((r) => r.node.id) });
      else return;
      e.preventDefault();
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const at = rows.findIndex((r) => r.node.id === selection.at(-1));
    const row = rows[at];
    const go = (i: number) => {
      const next = rows[Math.max(0, Math.min(rows.length - 1, i))];
      if (!next) return;
      select(next.node.id);
      tree.current?.querySelector(`[data-node="${next.node.id}"]`)?.scrollIntoView({ block: "nearest" });
    };
    if (e.key === "ArrowDown") go(at + 1);
    else if (e.key === "ArrowUp") go(at < 0 ? rows.length - 1 : at - 1);
    else if (e.key === "ArrowRight" && row?.node.kind === "folder") row.open ? go(at + 1) : toggle(row.node.id);
    else if (e.key === "ArrowLeft" && row)
      row.open ? toggle(row.node.id) : go(rows.findIndex((r) => r.node.id === row.node.parent));
    else if (e.key === "Enter" && row) act(row);
    else if (e.key === "F2" && row) edit(row.node);
    else if ((e.key === "Delete" || e.key === "Backspace") && selection.length) void removeNodes(selection);
    else return;
    e.preventDefault();
  };

  return (
    <aside className="sidebar">
      <div className="top" data-tauri-drag-region>
        <div className="brand">
          <img src="/logo.svg" alt="" />
          Postern
        </div>
        <span className="grow" data-tauri-drag-region />
        <IconButton label="New connection" onClick={() => createNode("connection", currentFolder())}>
          <Plus size={16} />
        </IconButton>
        <IconButton label="New folder" onClick={() => createNode("folder", currentFolder())}>
          <FolderPlus size={15} />
        </IconButton>
        <IconButton
          label="Add a platform, such as Proxmox or Kubernetes"
          onClick={(e) => openMenu(e, platformMenu(currentFolder()))}
        >
          <ServerCog size={15} />
        </IconButton>
        <IconButton
          label={`Hide sidebar (${keyHint("B")})`}
          onClick={() => patchSettings({ ui: { sidebarHidden: true } })}
        >
          <PanelLeftClose size={15} />
        </IconButton>
      </div>
      <div className="search">
        <Search size={14} />
        <input
          className="input"
          aria-label="Filter connections"
          placeholder="Filter"
          value={filter}
          spellCheck={false}
          onChange={(e) => setStore({ filter: e.target.value })}
          onKeyDown={(e) => {
            if (e.key === "Escape") setStore({ filter: "" });
            if (e.key === "ArrowDown") {
              tree.current?.focus();
              if (rows[0]) select(rows[0].node.id);
              e.preventDefault();
            }
            if (e.key === "Enter") {
              const first = rows.find((r) => r.node.kind === "connection");
              if (first) open(first.node);
            }
          }}
        />
        {filter && (
          <IconButton label="Clear the filter" small onClick={() => setStore({ filter: "" })}>
            <X size={13} />
          </IconButton>
        )}
      </div>
      <div
        ref={tree}
        className="tree"
        role="tree"
        aria-label="Connections"
        aria-multiselectable
        tabIndex={0}
        data-tree
        onKeyDown={onKey}
        onClick={(e) => {
          if (e.target === e.currentTarget) setStore({ selection: [] });
        }}
        onContextMenu={(e) => {
          if (e.target === e.currentTarget && inPane((e.target as HTMLElement).tagName)) {
            openMenu(e, [
              { label: "New connection…", icon: <Plus size={14} />, run: () => createNode("connection") },
              { label: "New folder…", icon: <FolderPlus size={14} />, run: () => createNode("folder") },
              {
                label: "Paste",
                icon: <ClipboardPaste size={14} />,
                hint: keyHint("V"),
                run: () => void pasteNodes(null),
              },
              null,
              ...platformMenu(),
              null,
              { label: "Import…", run: () => setStore({ section: "transfer" }) },
            ]);
          }
        }}
      >
        {rows.map((row) => {
          const { node, depth } = row;
          const hint = drop?.id === node.id ? `drop-${drop.where}` : "";
          const ping = reach[node.id];
          return (
            <div
              key={node.id}
              data-node={node.id}
              role="treeitem"
              aria-level={depth + 1}
              aria-selected={selection.includes(node.id)}
              aria-expanded={node.kind === "folder" ? row.open : undefined}
              tabIndex={-1}
              className={`tree-row ${selection.includes(node.id) ? "selected" : ""} ${hint}`}
              style={{ "--depth": depth } as React.CSSProperties}
              data-off={power[node.id] === "off" || undefined}
              title={node.kind === "folder" ? node.name : `${node.name}\n${targetOf(node)}`}
              onClick={(e) => {
                select(node.id, e);
                tree.current?.focus();
                if (node.kind === "folder" && !e.metaKey && !e.ctrlKey && !e.shiftKey) toggle(node.id);
              }}
              onDoubleClick={() => {
                if (node.kind === "connection") open(node);
              }}
              onPointerDown={(e) => drag(e, row)}
              onContextMenu={(e) => {
                const inside = selection.includes(node.id);
                if (!inside) select(node.id);
                openMenu(e, nodeMenu(node, inside ? nodes.filter((n) => selection.includes(n.id)) : [node]));
              }}
            >
              {node.kind === "folder" ? (
                <>
                  <ChevronRight size={14} className={`chevron ${row.open ? "open" : ""}`} />
                  <span className="folder" style={{ color: node.color ?? undefined }}>
                    {isShareRoot(node) ? (
                      <Users size={15} />
                    ) : node.platform ? (
                      <ServerCog size={15} />
                    ) : row.open ? (
                      <FolderOpen size={15} />
                    ) : (
                      <Folder size={15} />
                    )}
                  </span>
                </>
              ) : (
                <Arch node={node} glow={glow.get(node.id)} />
              )}
              <span className="name ellipsis">{node.name}</span>
              {node.favorite && <Star size={11} className="star" fill="currentColor" />}
              {node.kind === "connection" && (
                <span className="detail ellipsis">{targetOf(node) === node.name ? "" : targetOf(node)}</span>
              )}
              {isShareRoot(node) && <ShareState state={shares[node.id]} />}
              {node.platform && (
                <IconButton
                  label={`Refresh ${node.name}`}
                  small
                  onClick={(e) => {
                    e.stopPropagation();
                    void refreshPlatform(node.id);
                  }}
                >
                  <RefreshCw size={12} className={asking.includes(node.id) ? "turning" : ""} />
                </IconButton>
              )}
              {power[node.id] && ping === undefined && (
                <span className={`dot power-${power[node.id]}`} title={POWER[power[node.id]]} />
              )}
              {ping !== undefined && (
                <span
                  className={`dot ${ping === null ? "down" : "up"}`}
                  title={ping === null ? "No answer" : `Answers in ${ping} ms`}
                />
              )}
            </div>
          );
        })}
        {doc && !nodes.length && (
          <div className="empty">
            Nothing here yet. Add a connection, or bring them over from another tool.
            <Button tone="primary" onClick={() => createNode("connection")}>
              <Plus size={14} />
              New connection
            </Button>
            <Button onClick={() => setStore({ section: "transfer" })}>Import…</Button>
            <Button onClick={(e) => openMenu(e, platformMenu())}>Proxmox, vCenter, Kubernetes…</Button>
          </div>
        )}
        {nodes.length > 0 && !rows.length && <div className="empty">Nothing matches “{filter}”.</div>}
      </div>
      <Secrets />
      {update && (
        <button type="button" className="update-pill" onClick={() => setStore({ section: "updates" })}>
          <ArrowUpCircle size={16} />
          <span className="grow">Version {update.version} is ready</span>
        </button>
      )}
      {temporary && (
        <div className="unsaved">
          <span className="grow">Without a vault. Nothing here is saved.</span>
          <Button onClick={() => setKeeping(true)}>Save…</Button>
        </div>
      )}
      {keeping && (
        <Modal label="Save as a vault" onClose={() => setKeeping(false)}>
          <KeepVault onClose={() => setKeeping(false)} />
        </Modal>
      )}
      <div className="foot">
        <IconButton label="Credentials" onClick={() => setStore({ section: "credentials" })}>
          <KeyRound size={15} />
        </IconButton>
        <IconButton label="Snippets" onClick={() => setStore({ section: "snippets" })}>
          <ClipboardList size={15} />
        </IconButton>
        <span className="grow" />
        <IconButton label={`${temporary ? "Leave" : "Lock"} (${keyHint("L")})`} onClick={() => void lock()}>
          {temporary ? <LogOut size={15} /> : <Lock size={15} />}
        </IconButton>
        <IconButton label={`Settings (${keyHint(",")})`} onClick={() => setStore({ section: "appearance" })}>
          <Settings size={15} />
        </IconButton>
      </div>
      <Grip />
    </aside>
  );
}

/** Only what needs attention: people who wait, and a server that cannot be reached. */
function ShareState({ state }: { state?: State }) {
  const open = (e: React.MouseEvent) => {
    e.stopPropagation();
    setStore({ section: "shares" });
  };
  if (state?.requests?.length)
    return (
      <button type="button" className="badge" title="Would like to join" onClick={open}>
        {state.requests.length}
      </button>
    );
  if (state?.state === "offline" || state?.state === "problem")
    return (
      <IconButton label={state.message || "Offline"} small onClick={open}>
        {state.state === "offline" ? <CloudOff size={13} /> : <CloudAlert size={13} />}
      </IconButton>
    );
  return null;
}

function Grip() {
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    if (!dragging) return;
    const root = document.documentElement;
    const width = (e: PointerEvent) => Math.max(200, Math.min(480, e.clientX));
    const move = (e: PointerEvent) => root.style.setProperty("--side", `${width(e)}px`);
    const up = (e: PointerEvent) => {
      setDragging(false);
      void patchSettings({ ui: { sidebarWidth: width(e) } });
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", up);
    return () => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", up);
    };
  }, [dragging]);
  return (
    <div
      className="grip"
      role="separator"
      aria-orientation="vertical"
      onPointerDown={(e) => {
        e.preventDefault();
        setDragging(true);
      }}
    />
  );
}
