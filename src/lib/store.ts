import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { call, errorOf, inApp, listenToEngine } from "./bridge";
import { type Layout, type Side, split, viewsIn, without } from "./layout";
import { newNode } from "./model";
import type { Doc, Node, PendingPrompt, Settings, Status, Transfer, UiSettings } from "./types";

export type ViewKind = "terminal" | "rdp" | "vnc" | "files" | "tunnel";
export type View = {
  id: string;
  kind: ViewKind;
  node: Node;
  /** `null` for connections typed into the quick-connect box. */
  nodeId: string | null;
  state: "connecting" | "connected" | "closed" | "failed";
  message: string;
  code: string;
  username: string;
  session: string | null;
  since: number;
  /** Raised to connect again. */
  attempt: number;
  forwards: Record<string, { state: "listening" | "failed"; port: number; message: string }>;
  /** Output arrived while the tab was in the background. */
  unread: boolean;
};
export type Tab = { id: string; layout: Layout; focus: string };
export type Toast = { id: number; tone: "info" | "ok" | "bad"; text: string };
export type Question = {
  title: string;
  message?: string;
  confirm: string;
  danger?: boolean;
  input?: { label: string; value: string; secret?: boolean };
  resolve: (answer: string | null) => void;
};
export type Section =
  | "credentials"
  | "providers"
  | "snippets"
  | "hosts"
  | "history"
  | "appearance"
  | "terminal"
  | "security"
  | "vault"
  | "transfer"
  | "updates";

export const UI_DEFAULTS: UiSettings = {
  theme: "system",
  scheme: "Postern",
  fontSize: 13,
  fontFamily: "",
  scrollback: 10000,
  cursor: "block",
  copyOnSelect: false,
  pasteWarning: true,
  autoReconnect: true,
  confirmClose: true,
  probeHosts: false,
  checkUpdates: true,
  commandAsControl: true,
  sidebarWidth: 268,
  sidebarHidden: false,
  collapsed: [],
};

type State = {
  status: Status | null;
  doc: Doc | null;
  settings: Settings | null;
  tabs: Tab[];
  active: string | null;
  views: Record<string, View>;
  prompts: PendingPrompt[];
  transfers: Transfer[];
  toasts: Toast[];
  question: Question | null;
  section: Section | null;
  editing: Node | null;
  palette: { side: Side | null } | null;
  selection: string[];
  filter: string;
  broadcast: boolean;
  reach: Record<string, number | null>;
};

export const useStore = create<State>(() => ({
  status: null,
  doc: null,
  settings: null,
  tabs: [],
  active: null,
  views: {},
  prompts: [],
  transfers: [],
  toasts: [],
  question: null,
  section: null,
  editing: null,
  palette: null,
  selection: [],
  filter: "",
  broadcast: false,
  reach: {},
}));

const { getState: get, setState: set } = useStore;
export const getStore = get;
export const setStore = set;

export const useUi = () => useStore((s) => s.settings?.ui ?? UI_DEFAULTS);
export const ui = () => get().settings?.ui ?? UI_DEFAULTS;

// What a view can do for the rest of the app, by view id.
export type Handle = {
  focus: () => void;
  type?: (text: string) => void;
  find?: () => void;
  text?: () => string;
  keys?: (codes: string[]) => void;
};
export const handles = new Map<string, Handle>();

// Messages

let nextToast = 1;
export function toast(text: string, tone: Toast["tone"] = "info") {
  const id = nextToast++;
  set((s) => ({ toasts: [...s.toasts.slice(-3), { id, tone, text }] }));
  setTimeout(() => dismissToast(id), tone === "bad" ? 9000 : 4000);
}
export const dismissToast = (id: number) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));

/** Runs something and shows its error. Closing a dialog is not an error. */
export async function attempt<T>(work: () => Promise<T>): Promise<T | undefined> {
  try {
    return await work();
  } catch (e) {
    const error = errorOf(e);
    if (error.code !== "cancelled") toast(error.message, "bad");
    return undefined;
  }
}

/** Resolves to `null` when cancelled, and to the typed text (or an empty string) when confirmed. */
export const ask = (question: Omit<Question, "resolve">) =>
  new Promise<string | null>((resolve) => {
    get().question?.resolve(null);
    set({ question: { ...question, resolve } });
  });

// Vault and settings

export async function start() {
  await listenToEngine((event, payload) => {
    switch (event) {
      case "vault-changed":
        void refresh();
        break;
      case "locked":
        // Sessions keep running behind the lock screen. Anything that shows vault contents goes away.
        get().question?.resolve(null);
        set((s) => ({
          status: s.status && { ...s.status, unlocked: false },
          doc: null,
          prompts: [],
          question: null,
          section: null,
          editing: null,
          palette: null,
          filter: "",
        }));
        break;
      case "prompt":
        set((s) => ({ prompts: [...s.prompts, payload] }));
        break;
      case "prompt-closed":
        set((s) => ({ prompts: s.prompts.filter((p) => p.id !== payload.id) }));
        break;
      case "transfer":
        set((s) => {
          const known = s.transfers.some((t) => t.id === payload.id);
          const transfers = known
            ? s.transfers.map((t) => (t.id === payload.id ? payload : t))
            : [...s.transfers, payload];
          return { transfers };
        });
        if (payload.state === "failed") toast(`${payload.name}: ${payload.message}`, "bad");
        break;
    }
  });
  const settings = await call<Settings>("settings.get");
  set({ settings: { ...settings, ui: { ...UI_DEFAULTS, ...settings.ui } }, status: await call<Status>("app.status") });
  if (get().status?.unlocked) await refresh();
}

let refreshing: Promise<void> | null = null;
let again = false;
/** Loads the vault's contents. Calls that arrive during a load are answered by one more load. */
export function refresh(): Promise<void> {
  if (refreshing) {
    again = true;
    return refreshing;
  }
  refreshing = (async () => {
    do {
      again = false;
      try {
        const doc = await call<Doc>("vault.snapshot");
        set({ doc });
      } catch {
        return;
      }
    } while (again);
  })().finally(() => {
    refreshing = null;
  });
  return refreshing;
}

export async function reloadStatus() {
  set({ status: await call<Status>("app.status") });
  if (get().status?.unlocked) await refresh();
}

export async function patchSettings(patch: Partial<Omit<Settings, "ui">> & { ui?: Partial<UiSettings> }) {
  const current = get().settings;
  if (!current) return;
  const next = { ...current, ...patch, ui: { ...current.ui, ...patch.ui } };
  set({ settings: next });
  await attempt(() => call("settings.set", { patch: next }));
}

/** Opens every folder around an entry, so that it can be seen in the tree. */
export function reveal(parent: string | null) {
  const nodes = get().doc?.nodes ?? [];
  const around = new Set<string>();
  for (let at = parent; at && !around.has(at); at = nodes.find((n) => n.id === at)?.parent ?? null) around.add(at);
  const { collapsed } = ui();
  if (collapsed.some((id) => around.has(id)))
    void patchSettings({ ui: { collapsed: collapsed.filter((id) => !around.has(id)) } });
}

export const saveItem = (collection: string, item: object) => call<string>("item.save", { collection, item });

export async function deleteItems(collection: string, ids: string[]) {
  await attempt(() => call("item.delete", { collection, ids }));
}

// Sessions

const kindFor = (node: Node, view?: "sftp" | "tunnel"): ViewKind =>
  view === "tunnel"
    ? "tunnel"
    : view === "sftp" || node.protocol === "sftp"
      ? "files"
      : node.protocol === "rdp"
        ? "rdp"
        : node.protocol === "vnc"
          ? "vnc"
          : "terminal";

type OpenOptions = { view?: "sftp" | "tunnel"; side?: Side | null };

export function open(node: Node, { view, side }: OpenOptions = {}) {
  if (node.kind === "folder") return;
  if (node.protocol === "web") {
    if (inApp && node.id) void attempt(() => invoke("open_web", { id: node.id }));
    else if (node.web.url) window.open(node.web.url, "_blank", "noopener");
    return;
  }
  if (node.protocol === "app" || (node.protocol === "rdp" && node.rdp.external)) {
    void attempt(() => call("launch", { id: node.id }));
    return;
  }
  const id = crypto.randomUUID();
  const created: View = {
    id,
    kind: kindFor(node, view),
    node,
    nodeId: node.id || null,
    state: "connecting",
    message: "Connecting",
    code: "",
    username: "",
    session: null,
    since: 0,
    attempt: 0,
    forwards: {},
    unread: false,
  };
  set((s) => {
    const views = { ...s.views, [id]: created };
    const tab = s.tabs.find((t) => t.id === s.active);
    if (side && tab) {
      const next = { ...tab, layout: split(tab.layout, tab.focus, side, { view: id }), focus: id };
      return { views, section: null, tabs: s.tabs.map((t) => (t === tab ? next : t)) };
    }
    const added: Tab = { id, layout: { view: id }, focus: id };
    const at = s.tabs.findIndex((t) => t.id === s.active);
    return { views, section: null, active: id, tabs: at < 0 ? [...s.tabs, added] : s.tabs.toSpliced(at + 1, 0, added) };
  });
}

export const patchView = (id: string, patch: Partial<View>) =>
  set((s) => (s.views[id] ? { views: { ...s.views, [id]: { ...s.views[id], ...patch } } } : s));

export const patchTab = (id: string, patch: Partial<Tab>) =>
  set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));

export function activate(tab: string, view?: string) {
  set((s) => {
    const found = s.tabs.find((t) => t.id === tab);
    if (!found) return s;
    const views = { ...s.views };
    for (const id of viewsIn(found.layout)) if (views[id]?.unread) views[id] = { ...views[id], unread: false };
    const focus = view ?? found.focus;
    return { active: tab, section: null, views, tabs: s.tabs.map((t) => (t === found ? { ...t, focus } : t)) };
  });
  const focus = get().tabs.find((t) => t.id === tab)?.focus;
  // The pane becomes visible with this render, and hidden elements cannot take the focus.
  requestAnimationFrame(() => focus && handles.get(focus)?.focus());
}

export const focusedView = (): View | undefined => {
  const s = get();
  const tab = s.tabs.find((t) => t.id === s.active);
  return tab && s.views[tab.focus];
};

function drop(ids: string[]) {
  set((s) => {
    let { tabs, active } = s;
    const views = { ...s.views };
    for (const id of ids) {
      delete views[id];
      tabs = tabs.flatMap((tab) => {
        if (!viewsIn(tab.layout).includes(id)) return [tab];
        const layout = without(tab.layout, id);
        if (!layout) return [];
        return [{ ...tab, layout, focus: tab.focus === id ? viewsIn(layout)[0] : tab.focus }];
      });
    }
    if (active && !tabs.some((t) => t.id === active)) {
      const at = s.tabs.findIndex((t) => t.id === active);
      active = (tabs[Math.min(at, tabs.length - 1)] ?? null)?.id ?? null;
    }
    return { tabs, active, views, broadcast: tabs.length ? s.broadcast : false };
  });
  const next = focusedView();
  if (next) requestAnimationFrame(() => handles.get(next.id)?.focus());
}

/** Closes views, asking first when that would end live sessions. */
export async function close(ids: string[]) {
  const live = ids.map((id) => get().views[id]).filter((v) => v?.state === "connected" && v.kind !== "files");
  if (live.length && ui().confirmClose) {
    const title = live.length === 1 ? `Close ${live[0].node.name}?` : `Close ${live.length} sessions?`;
    const answer = await ask({
      title,
      message: "The connection ends, and so does anything still running in it.",
      confirm: "Close",
    });
    if (answer === null) return;
  }
  drop(ids);
}

export const closeTab = (id: string) => {
  const tab = get().tabs.find((t) => t.id === id);
  return tab ? close(viewsIn(tab.layout)) : Promise.resolve();
};

export const reconnect = (id: string) => {
  const view = get().views[id];
  if (!view) return;
  // Picks up edits made to the connection since it was opened.
  const node = get().doc?.nodes.find((n) => n.id === view.nodeId) ?? view.node;
  patchView(id, {
    node,
    attempt: view.attempt + 1,
    state: "connecting",
    message: "Connecting",
    code: "",
    session: null,
  });
};

/** Moves a whole tab next to a pane of another tab. */
export function dock(tabId: string, target: string, side: Side) {
  set((s) => {
    const moving = s.tabs.find((t) => t.id === tabId);
    const into = s.tabs.find((t) => viewsIn(t.layout).includes(target));
    if (!moving || !into || moving === into) return s;
    const layout = split(into.layout, target, side, moving.layout);
    const tabs = s.tabs
      .filter((t) => t !== moving)
      .map((t) => (t === into ? { ...t, layout, focus: moving.focus } : t));
    return { tabs, active: into.id };
  });
}

/** Gives one pane of a split tab a tab of its own. */
export function undock(view: string) {
  set((s) => {
    const from = s.tabs.find((t) => viewsIn(t.layout).includes(view));
    const layout = from && without(from.layout, view);
    if (!from || !layout) return s;
    const at = s.tabs.indexOf(from);
    // The tab may carry the id of the view that leaves, so the new one gets a fresh id.
    const added: Tab = { id: crypto.randomUUID(), layout: { view }, focus: view };
    const focus = from.focus === view ? viewsIn(layout)[0] : from.focus;
    const tabs = s.tabs.map((t) => (t === from ? { ...from, layout, focus } : t)).toSpliced(at + 1, 0, added);
    return { tabs, active: added.id };
  });
}

export function moveTab(id: string, before: string | null) {
  set((s) => {
    const tab = s.tabs.find((t) => t.id === id);
    if (!tab || id === before) return s;
    const rest = s.tabs.filter((t) => t !== tab);
    const at = before ? rest.findIndex((t) => t.id === before) : rest.length;
    return { tabs: rest.toSpliced(at < 0 ? rest.length : at, 0, tab) };
  });
}

/** Terminal input, also to the other panes of the tab while broadcasting. */
export function broadcastTargets(from: string): string[] {
  const s = get();
  if (!s.broadcast) return [from];
  const tab = s.tabs.find((t) => viewsIn(t.layout).includes(from));
  return tab ? viewsIn(tab.layout).filter((id) => s.views[id]?.kind === "terminal") : [from];
}

// Connections

export function edit(node: Node | null) {
  set({ editing: node });
}

export function createNode(kind: Node["kind"], parent: string | null = null) {
  edit(newNode(kind, parent));
}

/** The folder new entries go to: the selected one, or the one around the selection. */
export function currentFolder(): string | null {
  const { doc, selection } = get();
  const node = doc?.nodes.find((n) => n.id === selection.at(-1));
  return node ? (node.kind === "folder" ? node.id : node.parent) : null;
}

export async function removeNodes(ids: string[]) {
  const nodes = get().doc?.nodes.filter((n) => ids.includes(n.id)) ?? [];
  if (!nodes.length) return;
  const folder = nodes.some((n) => n.kind === "folder");
  const title = nodes.length === 1 ? `Delete ${nodes[0].name}?` : `Delete ${nodes.length} entries?`;
  const message = `${folder ? "Everything inside goes too. " : ""}You can get it back from a vault backup.`;
  if ((await ask({ title, message, confirm: "Delete", danger: true })) === null) return;
  await deleteItems("nodes", ids);
  set((s) => ({ selection: s.selection.filter((id) => !ids.includes(id)) }));
}

export async function copyLogin(id: string, field: "username" | "password" | "totp") {
  const result = await attempt(() => call<{ clearsIn: number }>("node.copy", { id, field }));
  if (!result) return;
  const what = { username: "User name", password: "Password", totp: "One-time code" }[field];
  toast(
    result.clearsIn ? `${what} copied. The clipboard is cleared in ${result.clearsIn} seconds.` : `${what} copied.`,
    "ok",
  );
}

export async function copyText(text: string, note = "Copied.") {
  if (await attempt(async () => (await call("clipboard.write", { text }), true))) toast(note, "ok");
}

export async function lock() {
  await attempt(() => call("vault.lock"));
}
