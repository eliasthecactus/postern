import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { call, errorOf, inApp, listenToEngine } from "./bridge";
import { join, type Layout, opposite, type Side, split, viewsIn, without } from "./layout";
import { merge } from "./merge";
import { newNode, newPlatform, PLATFORMS, PROTOCOLS, targetOf } from "./model";
import { openLink } from "./platform";
import { parseQuick } from "./quick";
import { mayEdit, shareAt } from "./shares";
import { orderAt } from "./tree";
import type {
  Doc,
  How,
  Invocation,
  Node,
  Offer,
  Pane,
  PendingPrompt,
  PlatformKind,
  Power,
  Protocol,
  RunAnswer,
  Settings,
  ShareState,
  Status,
  Transfer,
  UiSettings,
} from "./types";
import { serveWanted, takeInvocations } from "./wanted";

export type ViewKind = "terminal" | "rdp" | "vnc" | "guacamole" | "files" | "tunnel";
export type View = {
  id: string;
  kind: ViewKind;
  node: Node;
  /** `null` for connections typed into the quick-connect box. */
  nodeId: string | null;
  /** Another way to reach a machine of a platform than the entry says. */
  as: { protocol?: Protocol; view?: "text" | "logs" | "enhanced" };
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
  /** A password for `sudo` is at hand. */
  password: boolean;
  /** Its output goes to a recording. */
  recording: boolean;
  /** Files that were copied on the remote desktop and can be fetched. */
  copied: { names: string[]; bytes: number } | null;
};
export type Tab = { id: string; layout: Layout; focus: string };
export type Toast = {
  id: number;
  tone: "info" | "ok" | "bad";
  text: string;
  action?: { label: string; run: () => void };
};
export type Question = {
  id: number;
  title: string;
  message?: string;
  confirm: string;
  danger?: boolean;
  input?: { label: string; value: string; secret?: boolean };
  resolve: (answer: string | null) => void;
};
export type Section =
  | "shares"
  | "credentials"
  | "providers"
  | "snippets"
  | "hosts"
  | "history"
  | "recordings"
  | "trash"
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
  sudo: "offer",
  restoreTabs: false,
  filesBeside: false,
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
  palette: { side: Side | null; query?: string; offer?: Offer } | null;
  selection: string[];
  filter: string;
  broadcast: boolean;
  reach: Record<string, number | null>;
  /** Whether machines of a platform run, as of the last refresh. */
  power: Record<string, Power>;
  /** Platforms that are being asked right now. */
  asking: string[];
  /** How the shared vaults are doing. */
  shares: Record<string, ShareState>;
  /** The dialog for sharing something, and the folder it was opened for. */
  sharing: { folder: Node | null } | null;
  /** The file of the vault that the open sessions belong to. */
  sessionsOf: string | null;
  /** From the command line, and not done yet. */
  wanted: Invocation[];
  /** Where something that is being dragged would go. */
  drop: { tab?: string; box?: React.CSSProperties } | null;
  /** The focused session has the whole screen for itself. */
  fullscreen: boolean;
  /** What was open when the app was closed, as long as nobody decided about it. */
  lastTabs: Pane[];
  /** Entries that are being changed together. */
  bulk: string[] | null;
  /** The dialog for running a command on many servers, with what it starts with. */
  runner: { ids: string[]; body: string } | null;
  /** The answers of commands that run on many servers, by run and by connection. */
  runs: Record<string, { answers: Record<string, RunAnswer>; over: boolean }>;
  /** Files that were cut or copied in a file list. `view` is `null` for this computer. */
  fileClip: { view: string | null; paths: string[]; cut: boolean } | null;
  /** Connections that were copied, and the text that went to the clipboard for them. */
  nodeClip: { ids: string[]; text: string } | null;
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
  power: {},
  asking: [],
  shares: {},
  sharing: null,
  sessionsOf: null,
  wanted: [],
  drop: null,
  fullscreen: false,
  lastTabs: [],
  bulk: null,
  runner: null,
  runs: {},
  fileClip: null,
  nodeClip: null,
}));

const { getState: get, setState: set } = useStore;
export const getStore = get;
export const setStore = set;

export const useUi = () => useStore((s) => s.settings?.ui ?? UI_DEFAULTS);
export const ui = () => get().settings?.ui ?? UI_DEFAULTS;

// What a view can do for the rest of the app, by view id.
export type Handle = {
  focus: () => void;
  /** Copies and pastes whatever fits: text, or files. */
  copy?: () => void;
  paste?: () => void;
  type?: (text: string) => void;
  find?: () => void;
  text?: () => string;
  keys?: (codes: string[]) => void;
  password?: () => void | Promise<void>;
};
export const handles = new Map<string, Handle>();

// Messages

let nextToast = 1;
export function toast(text: string, tone: Toast["tone"] = "info", action?: Toast["action"]) {
  const id = nextToast++;
  set((s) => ({ toasts: [...s.toasts.slice(-3), { id, tone, text, action }] }));
  setTimeout(() => dismissToast(id), action ? 12_000 : tone === "bad" ? 9000 : 4000);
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

let nextQuestion = 1;
/** Resolves to `null` when cancelled, and to the typed text (or an empty string) when confirmed. */
export const ask = (question: Omit<Question, "id" | "resolve">) =>
  new Promise<string | null>((resolve) => {
    get().question?.resolve(null);
    set({ question: { ...question, id: nextQuestion++, resolve } });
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
          ...(payload.ended && NO_SESSIONS),
          ...(!payload.ended && { views: withoutPasswords(s.views) }),
          status: s.status && { ...s.status, unlocked: false, temporary: false },
          doc: null,
          prompts: [],
          question: null,
          section: null,
          editing: null,
          palette: null,
          filter: "",
          power: {},
          asking: [],
          shares: {},
          sharing: null,
          bulk: null,
          runner: null,
          runs: {},
          fileClip: null,
          nodeClip: null,
          toasts: s.toasts.filter((t) => !t.action),
        }));
        break;
      case "invocation":
        void takeInvocations();
        break;
      case "prompt":
        set((s) => ({ prompts: [...s.prompts, payload] }));
        break;
      case "prompt-closed":
        set((s) => ({ prompts: s.prompts.filter((p) => p.id !== payload.id) }));
        break;
      case "platform":
        set((s) => ({ power: { ...s.power, ...payload.power } }));
        break;
      case "share": {
        const { [payload.id as string]: before, ...others } = get().shares;
        set({ shares: payload.state === "ended" ? others : { ...others, [payload.id]: payload } });
        const known = new Set(before?.requests?.map((r) => r.id));
        for (const r of (payload as ShareState).requests ?? [])
          if (!known.has(r.id)) toast(`${r.name} would like to join ${shareName(payload.id)}.`);
        const { stuck } = payload as ShareState;
        if (stuck && stuck !== before?.stuck) toast(`${shareName(payload.id)}: ${stuck}`, "bad");
        break;
      }
      case "share-lost":
        toast(`${payload.name} is no longer shared with you, so its entries are gone from here.`, "bad");
        break;
      case "share-kept":
        toast(`Someone else changed the same thing. What you had is still there as ${payload.name}.`);
        break;
      case "share-undone":
        toast(
          `You can only use ${payload.name} now, not change it.${
            payload.folder ? ` What you had changed there is in the folder ${payload.folder}.` : ""
          }`,
          "bad",
        );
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
        else if (payload.state === "done" && payload.message) toast(payload.message, "ok");
        break;
      case "notice":
        toast(payload.text, payload.kind === "error" ? "bad" : "info");
        break;
      case "run":
        set((s) => {
          const run = s.runs[payload.id] ?? { answers: {}, over: false };
          const next =
            payload.state === "over"
              ? { ...run, over: true }
              : { ...run, answers: { ...run.answers, [payload.nodeId]: payload } };
          return { runs: { ...s.runs, [payload.id]: next } };
        });
        break;
    }
  });
  const settings = await call<Settings>("settings.get");
  set({ settings: { ...settings, ui: { ...UI_DEFAULTS, ...settings.ui } } });
  await reloadStatus(false);
  await takeInvocations();
}

/** The lock makes the engine forget what was typed to sign in. Saved passwords come back with the vault. */
const withoutPasswords = (views: State["views"]) =>
  Object.fromEntries(Object.entries(views).map(([id, v]) => [id, v.nodeId ? v : { ...v, password: false }]));

const NO_SESSIONS = {
  tabs: [],
  active: null,
  views: {},
  transfers: [],
  broadcast: false,
  lastTabs: [],
} satisfies Partial<State>;

async function loadShares() {
  const before = get().shares;
  const states = await call<ShareState[]>("share.states").catch(() => []);
  // What an event brought while the answer was on its way is newer than the answer.
  const heard = Object.entries(get().shares).filter(([id, s]) => s !== before[id]);
  set({ shares: { ...Object.fromEntries(states.map((s) => [s.id, s])), ...Object.fromEntries(heard) } });
}

export const shareName = (id: string) =>
  get().doc?.nodes.find((n) => n.id === id)?.name ??
  get().doc?.shares.find((s) => s.id === id)?.name ??
  "a shared vault";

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

export async function reloadStatus(serve = true) {
  const status = await call<Status>("app.status");
  set((s) => ({
    status,
    // The sessions belong to the vault that was open before. Whoever opens another one must not see them.
    ...(s.status && status.owner !== s.status.owner && NO_SESSIONS),
    ...(status.unlocked && { sessionsOf: status.temporary ? null : status.vaultPath }),
  }));
  if (status.unlocked) {
    await Promise.all([refresh(), loadShares()]);
    // These wanted to connect again while the vault was locked.
    for (const v of Object.values(get().views)) if (v.state === "failed" && v.code === "locked") reconnect(v.id);
    await loadTabs();
  }
  if (serve) await serveWanted();
}

/** For connections without a vault: everything works, nothing is written down. */
export async function openTemporary(): Promise<boolean> {
  const live = Object.values(get().views).filter((v) => v.state === "connected").length;
  if (live) {
    const answer = await ask({
      title: live === 1 ? "End the session behind the lock?" : `End the ${live} sessions behind the lock?`,
      message: "They belong to the locked vault, and nobody may see them without its password.",
      confirm: "End and go on",
      danger: true,
    });
    if (answer === null) return false;
  }
  const opened = await attempt(async () => (await call("vault.temporary"), true));
  if (opened) await reloadStatus(false);
  return !!opened;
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

type Kept = "nodes" | "credentials" | "providers" | "snippets" | "workspaces";
/** What someone changed since they saw `base`, on top of how the item is now. */
export function onTop<T extends { id: string }>(collection: Kept, item: T, base: T): T {
  const now = (get().doc?.[collection] as { id: string }[] | undefined)?.find((i) => i.id === item.id);
  return now ? merge(base, item, { ...base, ...now }) : item;
}

export const saveItem = (collection: Kept, item: object) => call<string>("item.save", { collection, item });

/** Moves things to the trash, with a way back right there. `what` says what is gone. */
export async function deleteItems(collection: string, ids: string[], what?: string) {
  const id = await attempt(() => call<string | null>("item.delete", { collection, ids }));
  if (id && what) toast(`${what} deleted.`, "ok", { label: "Undo", run: () => void restoreTrash(id) });
  return id !== undefined;
}

export async function restoreTrash(id: string) {
  const back = await attempt(() => call<string[]>("trash.restore", { id }));
  if (!back) return;
  await refresh();
  const nodes = get().doc?.nodes.filter((n) => back.includes(n.id)) ?? [];
  if (nodes.length) {
    set({ selection: nodes.map((n) => n.id) });
    reveal(nodes[0].parent);
  }
}

// Sessions

function kindFor(node: Node, view?: How): ViewKind {
  if (view === "tunnel") return "tunnel";
  if (view === "sftp") return "files";
  switch (node.protocol) {
    case "sftp":
      return "files";
    case "rdp":
    case "vnc":
    case "guacamole":
      return node.protocol;
    case "hyperv":
      return "rdp";
    case "proxmox":
      return node.remote?.kind === "vm" && view !== "text" ? "vnc" : "terminal";
    default:
      return "terminal";
  }
}

type OpenOptions = { view?: How; protocol?: Protocol; side?: Side | null };

/** The view for an entry, or nothing when it has no address. */
async function prepare(entry: Node, { view, protocol }: OpenOptions): Promise<View | null> {
  let node = protocol ? { ...entry, protocol } : entry;
  // Machines get their address from the platform, at the moment when it is needed.
  if (node.remote && PROTOCOLS[node.protocol].host && (protocol || !node.host)) {
    const host = await call<string>("platform.address", { id: node.id }).catch((e) => {
      if (!node.host) toast(errorOf(e).message, "bad");
      return node.host;
    });
    if (!host) return null;
    node = { ...node, host };
  }
  return {
    id: crypto.randomUUID(),
    kind: kindFor(node, view),
    node,
    nodeId: node.id || null,
    as: { protocol, view: view === "sftp" || view === "tunnel" ? undefined : view },
    state: "connecting",
    message: "Connecting",
    code: "",
    username: "",
    session: null,
    since: 0,
    attempt: 0,
    forwards: {},
    unread: false,
    password: false,
    recording: false,
    copied: null,
  };
}

export async function open(entry: Node, options: OpenOptions = {}) {
  if (entry.kind === "folder") return;
  const { protocol, side } = options;
  const node = protocol ? { ...entry, protocol } : entry;
  if (node.protocol === "web") {
    if (inApp && node.id) void attempt(() => invoke("open_web", { id: node.id }));
    else if (node.web.url) openLink(/^https?:\/\//i.test(node.web.url) ? node.web.url : `https://${node.web.url}`);
    return;
  }
  if (node.protocol === "app" || (node.protocol === "rdp" && node.rdp.external)) {
    void attempt(() => call("launch", { id: node.id }));
    return;
  }
  const created = await prepare(entry, options);
  if (!created) return;
  const { id } = created;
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
  if (!get().status?.unlocked)
    return patchView(id, { state: "failed", code: "locked", message: WAITING, session: null });
  // Picks up edits made to the connection since it was opened.
  const found = get().doc?.nodes.find((n) => n.id === view.nodeId);
  const node = found ? { ...found, protocol: view.as.protocol ?? found.protocol } : view.node;
  patchView(id, {
    node,
    attempt: view.attempt + 1,
    state: "connecting",
    message: "Connecting",
    code: "",
    session: null,
    recording: false,
    copied: null,
  });
};
/** A lost session needs its login again, and the vault has it. */
export const WAITING = "The vault is locked. This connects again as soon as it is open.";

/** What can be dragged around: a whole tab, or one pane of a split tab. */
export type Moving = { tab: string } | { view: string };

/** Takes it out of where it is. */
function lift(tabs: Tab[], moving: Moving): { rest: Tab[]; from: Tab; layout: Layout; focus: string } | null {
  if ("tab" in moving) {
    const from = tabs.find((t) => t.id === moving.tab);
    return from ? { rest: tabs.filter((t) => t !== from), from, layout: from.layout, focus: from.focus } : null;
  }
  const { view } = moving;
  const from = tabs.find((t) => viewsIn(t.layout).includes(view));
  if (!from) return null;
  const left = without(from.layout, view);
  const rest = left
    ? tabs.map((t) => (t === from ? { ...t, layout: left, focus: t.focus === view ? viewsIn(left)[0] : t.focus } : t))
    : tabs.filter((t) => t !== from);
  return { rest, from, layout: { view }, focus: view };
}

const focusSoon = (view: string) => requestAnimationFrame(() => handles.get(view)?.focus());

/** Puts a tab or a pane next to another pane. */
export function dock(moving: Moving, target: string, side: Side) {
  const lifted = lift(get().tabs, moving);
  const into = lifted?.rest.find((t) => viewsIn(t.layout).includes(target));
  if (!lifted || !into) return;
  const layout = split(into.layout, target, side, lifted.layout);
  const tabs = lifted.rest.map((t) => (t === into ? { ...t, layout, focus: lifted.focus } : t));
  set({ tabs, active: into.id });
  focusSoon(lifted.focus);
}

// Most recent first, to know what was on the screen before the current tab.
let visited: string[] = [];
useStore.subscribe((s, before) => {
  if (s.active && s.active !== before.active) visited = [s.active, ...visited.filter((id) => id !== s.active)];
});

/** Moves a tab to one side, with the tab that was open before it on the other. Alone, it asks what to put there. */
export function splitOff(tabId: string, side: Side) {
  const { tabs } = get();
  const tab = tabs.find((t) => t.id === tabId);
  if (!tab) return;
  const at = tabs.indexOf(tab);
  const seen = visited.flatMap((id) => tabs.find((t) => t.id === id && t !== tab) ?? []);
  const other = seen[0] ?? tabs[at - 1] ?? tabs[at + 1];
  if (!other) return set({ palette: { side: opposite(side) } });
  const joined = { ...other, layout: join(other.layout, side, tab.layout), focus: tab.focus };
  set({ tabs: tabs.filter((t) => t !== tab).map((t) => (t === other ? joined : t)), active: other.id });
  focusSoon(tab.focus);
}

/** Gives one pane of a split tab a tab of its own: before another tab, at the end, or next to the old one. */
export function undock(view: string, before?: string | null) {
  const { tabs } = get();
  const lifted = lift(tabs, { view });
  if (!lifted) return;
  // Alone in its tab, it only changes places.
  if (!lifted.rest.some((t) => t.id === lifted.from.id)) {
    if (before !== undefined) moveTab(lifted.from.id, before);
    return;
  }
  // The old tab may carry the id of the view that leaves, so the new one gets a fresh id.
  const added: Tab = { id: crypto.randomUUID(), layout: lifted.layout, focus: view };
  const { rest } = lifted;
  const next = before ? rest.findIndex((t) => t.id === before) : -1;
  const at = before === undefined ? rest.findIndex((t) => t.id === lifted.from.id) + 1 : next < 0 ? rest.length : next;
  set({ tabs: rest.toSpliced(at, 0, added), active: added.id });
  focusSoon(view);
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
  // In full screen, nothing would show that the others get it too.
  if (!s.broadcast || s.fullscreen) return [from];
  const tab = s.tabs.find((t) => viewsIn(t.layout).includes(from));
  return tab ? viewsIn(tab.layout).filter((id) => s.views[id]?.kind === "terminal") : [from];
}

// Tabs that come back

/** How a tab is written down. Connections that are not saved cannot come back. */
export function paneOf(layout: Layout, views: Record<string, View>): Pane | null {
  if ("view" in layout) {
    const view = views[layout.view];
    if (!view?.nodeId) return null;
    const how =
      view.kind === "tunnel"
        ? "tunnel"
        : view.kind === "files" && view.node.protocol !== "sftp"
          ? "sftp"
          : view.as.view;
    return { nodeId: view.nodeId, ...(how && { view: how }), ...(view.as.protocol && { protocol: view.as.protocol }) };
  }
  const [a, b] = [paneOf(layout.a, views), paneOf(layout.b, views)];
  return a && b ? { dir: layout.dir, ratio: layout.ratio, a, b } : (a ?? b);
}

export const panesNow = () => get().tabs.flatMap((t) => paneOf(t.layout, get().views) ?? []);

/** The connections in it that still exist. */
export function nodesIn(pane: Pane, nodes: Node[]): Node[] {
  if ("nodeId" in pane) return nodes.filter((n) => n.id === pane.nodeId && n.kind === "connection");
  return [...nodesIn(pane.a, nodes), ...nodesIn(pane.b, nodes)];
}

type Placed = { layout: Layout; views: View[] };
async function placePane(pane: Pane): Promise<Placed | null> {
  if ("nodeId" in pane) {
    const [entry] = nodesIn(pane, get().doc?.nodes ?? []);
    const view = entry && (await prepare(entry, { view: pane.view, protocol: pane.protocol }));
    return view ? { layout: { view: view.id }, views: [view] } : null;
  }
  const [a, b] = await Promise.all([placePane(pane.a), placePane(pane.b)]);
  if (!a || !b) return a ?? b;
  const { dir, ratio } = pane;
  return { layout: { dir, ratio, a: a.layout, b: b.layout }, views: [...a.views, ...b.views] };
}

/** Opens tabs as they were written down, next to the ones that are open. */
export async function openPanes(panes: Pane[]) {
  const placed = (await Promise.all(panes.map(placePane))).filter((p) => p !== null);
  if (!placed.length) return toast("None of these connections exist any more.", "bad");
  const added: Tab[] = placed.map(({ layout, views }) => ({
    id: crypto.randomUUID(),
    layout,
    focus: views[0].id,
  }));
  set((s) => ({
    views: { ...s.views, ...Object.fromEntries(placed.flatMap((p) => p.views).map((v) => [v.id, v])) },
    tabs: [...s.tabs, ...added],
    active: added[0].id,
    section: null,
  }));
}

/** The vault whose last tabs were looked at. Only its file gets the tabs of now. */
let tabsOf: number | null = null;
let written = "";
async function loadTabs() {
  const { status } = get();
  if (!status?.unlocked || status.temporary) return;
  if (tabsOf !== status.owner) {
    const saved = await call<Pane[] | null>("tabs.load").catch(() => null);
    tabsOf = status.owner;
    written = JSON.stringify(saved ?? []);
    const nodes = get().doc?.nodes ?? [];
    const last = (saved ?? []).filter((pane) => nodesIn(pane, nodes).length);
    if (last.length && !get().tabs.length) {
      if (ui().restoreTabs) await openPanes(last);
      else set({ lastTabs: last });
    }
  }
  await saveTabs();
}

async function saveTabs() {
  const { status, lastTabs } = get();
  if (!status?.unlocked || status.temporary || tabsOf !== status.owner) return;
  const tabs = panesNow();
  // An empty window must not replace what someone may still want back.
  const text = JSON.stringify(tabs);
  if (text === written || (!tabs.length && lastTabs.length)) return;
  written = text;
  await call("tabs.save", { tabs }).catch(() => {
    written = "";
  });
}

let saving: ReturnType<typeof setTimeout> | undefined;
useStore.subscribe((s, before) => {
  if (s.tabs === before.tabs && s.lastTabs === before.lastTabs) return;
  clearTimeout(saving);
  saving = setTimeout(() => void saveTabs(), 1000);
});

export async function saveWorkspace() {
  const tabs = panesNow();
  if (!tabs.length) return toast("Open some saved connections first. A workspace remembers them as tabs.");
  const name = await ask({
    title: "Save the open tabs as a workspace",
    message: "It opens them again together, split as they are now.",
    confirm: "Save",
    input: { label: "Name", value: "" },
  });
  if (!name?.trim()) return;
  if (await attempt(() => saveItem("workspaces", { id: "", name: name.trim(), tabs })))
    toast(`${name.trim()} is on the start page.`, "ok");
}

// Connections

export function edit(node: Node | null) {
  set({ editing: node });
}

export function createNode(kind: Node["kind"], parent: string | null = null) {
  edit(newNode(kind, parent));
}
export function createPlatform(kind: PlatformKind, parent: string | null = null) {
  edit({ ...newNode("folder", parent), name: PLATFORMS[kind].label, platform: newPlatform(kind) });
}

/** The folder new entries go to: the selected one, or the one around the selection. */
export function currentFolder(): string | null {
  const { doc, selection } = get();
  const node = doc?.nodes.find((n) => n.id === selection.at(-1));
  return node ? (node.kind === "folder" ? node.id : node.parent) : null;
}

export async function removeNodes(ids: string[]) {
  // What a platform reports comes back with the next refresh, unless the platform itself goes.
  const nodes =
    get().doc?.nodes.filter((n) => ids.includes(n.id) && (!n.remote || ids.includes(n.remote.platformId))) ?? [];
  if (!nodes.length) {
    if (ids.length) toast("These entries come from their platform. Delete its folder to remove them.");
    return;
  }
  const folder = nodes.some((n) => n.kind === "folder");
  const shared = nodes.find((n) => n.share)?.share;
  const title = nodes.length === 1 ? `Delete ${nodes[0].name}?` : `Delete ${nodes.length} entries?`;
  const message = `${folder ? "Everything inside goes too. " : ""}${
    shared ? `This is for everyone in ${shareName(shared)}.` : "It stays in the trash for 30 days."
  }`;
  if ((await ask({ title, message, confirm: "Delete", danger: true })) === null) return;
  await deleteItems(
    "nodes",
    nodes.map((n) => n.id),
    nodes.length === 1 ? nodes[0].name : `${nodes.length} entries`,
  );
  set((s) => ({ selection: s.selection.filter((id) => !ids.includes(id)) }));
}

/** Moving something into or out of a shared vault concerns others, so it is said before it happens. */
export async function moveNodes(ids: string[], parent: string | null, order: number) {
  const { doc } = get();
  if (!doc) return;
  const moving = doc.nodes.filter((n) => ids.includes(n.id) && n.share !== n.id);
  const target = shareAt(doc, parent);
  const from = moving.find((n) => n.share && n.share !== target)?.share;
  // Machines of a platform are everyone's own list, wherever they are.
  const joins = target && moving.some((n) => n.share !== target && !n.remote);
  const what = moving.length === 1 ? moving[0].name : `${moving.length} entries`;
  // Without the right to do it, the engine says so by itself.
  if ((from || joins) && mayEdit(doc, target) && mayEdit(doc, from ?? null)) {
    const message = [
      joins &&
        `Everyone in ${shareName(target)} will have it. Passwords that are saved right in an entry become readable for them. Your saved credentials stay yours.`,
      from && `It disappears for everyone else in ${shareName(from)}.`,
    ];
    const title = joins ? `Share ${what}?` : `Take ${what} out of ${from && shareName(from)}?`;
    const confirm = joins ? "Share" : "Take out";
    if ((await ask({ title, message: message.filter(Boolean).join(" "), confirm })) === null) return;
  }
  await attempt(() => call("node.move", { ids, parent, order }));
}

/** Copies connections. Their addresses go to the clipboard, so that they can be pasted elsewhere too. */
export async function copyNodes(ids: string[]) {
  const nodes = get().doc?.nodes.filter((n) => ids.includes(n.id)) ?? [];
  if (!nodes.length) return;
  const text = nodes.map((n) => (n.kind === "folder" ? n.name : targetOf(n) || n.name)).join("\n");
  if (!(await attempt(async () => (await call("clipboard.write", { text }), true)))) return;
  set({ nodeClip: { ids, text } });
  toast(nodes.length === 1 ? `${nodes[0].name} copied.` : `${nodes.length} entries copied.`, "ok");
}

/** Puts copied connections into a folder. Text with addresses becomes new connections. */
export async function pasteNodes(parent: string | null) {
  const text = (await attempt(() => call<string>("clipboard.read"))) ?? "";
  const { nodeClip, doc } = get();
  if (!doc) return;
  const share = shareAt(doc, parent);
  const agreed = async (what: string) =>
    !share ||
    (await ask({
      title: `Add ${what} to ${shareName(share)}?`,
      message: "Everyone in it will have it, with the login that is saved in it.",
      confirm: "Add",
    })) !== null;
  if (nodeClip && nodeClip.text === text) {
    const many = nodeClip.ids.length;
    const only = doc.nodes.find((n) => n.id === nodeClip.ids[0]);
    if (!(await agreed(many === 1 ? (only?.name ?? "it") : `${many} entries`))) return;
    const added = await attempt(() => call<string[]>("node.paste", { ids: nodeClip.ids, parent }));
    if (!added) return;
    await refresh();
    set({ selection: added });
    reveal(parent);
    return;
  }
  const lines = text.split(/\r?\n/).map((l) => l.trim());
  const found = lines.filter(Boolean).map((line) => parseQuick(line));
  if (!found.length || found.length > 200 || found.some((n) => !n))
    return toast("Copy some connections first, or addresses such as user@host, one per line.");
  if (!(await agreed(found.length === 1 ? found[0]?.name || "it" : `${found.length} connections`))) return;
  const base = orderAt(doc.nodes, parent, null, true, new Set());
  const added = await attempt(async () => {
    const ids: string[] = [];
    for (const [i, node] of found.entries()) ids.push(await saveItem("nodes", { ...node, parent, order: base + i }));
    return ids;
  });
  if (!added) return;
  await refresh();
  set({ selection: added });
  reveal(parent);
  toast(added.length === 1 ? "One connection added." : `${added.length} connections added.`, "ok");
}

// Platforms

export const platformOf = (node: Node) =>
  node.remote ? get().doc?.nodes.find((n) => n.id === node.remote?.platformId)?.platform : null;

/** Asks a platform what is on it. A quiet refresh gives up where a person would have to answer something. */
export async function refreshPlatform(id: string, quiet = false) {
  if (get().asking.includes(id)) return;
  set((s) => ({ asking: [...s.asking, id] }));
  try {
    const found = await call<{ total: number; changed: number; removed: number } | null>("platform.refresh", {
      id,
      quiet,
    });
    if (found && !quiet) toast(found.total === 1 ? "One entry." : `${found.total} entries.`, "ok");
  } catch (e) {
    const { code, message } = errorOf(e);
    if (!quiet && code !== "cancelled") toast(message, "bad");
  } finally {
    set((s) => ({ asking: s.asking.filter((x) => x !== id) }));
  }
}

export function refreshPlatforms() {
  for (const n of get().doc?.nodes ?? []) if (n.platform?.autoRefresh) void refreshPlatform(n.id, true);
}

export type PowerAction = "start" | "shutdown" | "reboot" | "stop" | "suspend";
export async function switchPower(node: Node, action: PowerAction) {
  if (action === "stop") {
    const message = "This is like pulling the plug. What was not saved inside is lost.";
    if ((await ask({ title: `Stop ${node.name} at once?`, message, confirm: "Stop", danger: true })) === null) return;
  }
  const done = {
    start: "is starting",
    shutdown: "is shutting down",
    reboot: "is restarting",
    stop: "was stopped",
    suspend: "is being suspended",
  };
  if (!(await attempt(async () => (await call("platform.power", { id: node.id, action }), true)))) return;
  toast(`${node.name} ${done[action]}.`, "ok");
  const platform = node.remote?.platformId;
  // The platform needs a moment until it reports the new state.
  if (platform) for (const wait of [1500, 8000]) setTimeout(() => void refreshPlatform(platform, true), wait);
}

export async function openConsole(node: Node, browser: boolean) {
  await attempt(async () => {
    if (inApp) await invoke("open_console", { id: node.id, browser });
    else window.open(await call<string>("platform.console", { id: node.id, browser }), "_blank", "noopener");
  });
}

export async function copyLogin(id: string, field: "username" | "password" | "totp") {
  copied(await attempt(() => call("node.copy", { id, field })), field);
}

export function copied(result: { clearsIn: number } | undefined, field: "username" | "password" | "totp") {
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

/** Types the password that belongs to a session. A terminal checks first whether something asks for it. */
export function typePassword(id: string) {
  const handle = handles.get(id);
  if (handle?.password) return void handle.password();
  const session = get().views[id]?.session;
  if (session) void attempt(() => call("session.typePassword", { id: session })).then(() => handle?.focus());
}

export async function lock() {
  const { status, doc, views } = get();
  const kept = doc && [doc.nodes, doc.credentials, doc.providers, doc.snippets].some((list) => list.length > 0);
  if (status?.temporary && (kept || Object.values(views).some((v) => v.state === "connected"))) {
    const answer = await ask({
      title: "Close without saving?",
      message: "Your sessions end, and what you added here is gone. You can also save it as a vault first.",
      confirm: "Close",
      danger: true,
    });
    if (answer === null) return;
  }
  await attempt(() => call("vault.lock"));
}
