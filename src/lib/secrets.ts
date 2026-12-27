// The secrets of a Secret Server: its folders, what is in them, and opening them as sessions.

import { create } from "zustand";
import { call } from "./bridge";
import type { Side } from "./layout";
import { newNode } from "./model";
import { attempt, copied, currentFolder, edit, open, toast, useStore } from "./store";
import type { Doc, Node, Protocol, Provider, SecretSummary } from "./types";

type Folder = { id: string; name: string; parent: string | null };
type Shelf = { folders: Folder[]; secrets: Record<string, SecretSummary[]> };

type State = {
  /** By provider. Nothing is asked for before someone opens it, because that can mean signing in. */
  shelves: Record<string, Shelf>;
  /** Providers, and folders as `provider/folder`. */
  open: string[];
  busy: string[];
  /** The providers that someone turned to since the vault was opened, each with the version it had then. */
  chosen: string[];
};
const NOTHING: State = { shelves: {}, open: [], busy: [], chosen: [] };
export const useSecrets = create<State>(() => NOTHING);
const { getState: get, setState: set } = useSecrets;

useStore.subscribe((now, before) => {
  if (before.doc && !now.doc) set(NOTHING);
});

/** The providers whose secrets can be browsed and opened. */
export const secretServers = (doc: Doc | null): Provider[] =>
  doc?.providers.filter((p) => p.kind === "secretServer" || p.kind === "delineaPlatform") ?? [];

const version = (provider: Provider) => `${provider.id}@${provider.updatedAt}`;

export const choose = (provider: Provider) =>
  set((s) => ({ chosen: [...s.chosen.filter((c) => c !== version(provider)), version(provider)] }));

const chooseById = (id: string) => {
  const provider = useStore.getState().doc?.providers.find((p) => p.id === id);
  if (provider) choose(provider);
};

/**
 * Whether what someone types may go to this server without another word. In a shared vault, others can add a server or
 * change its address.
 */
export const isTrusted = (provider: Provider, chosen: string[]) =>
  !provider.share || chosen.includes(version(provider));

async function during<T>(key: string, work: () => Promise<T>): Promise<T | undefined> {
  if (get().busy.includes(key)) return;
  set((s) => ({ busy: [...s.busy, key] }));
  const done = await attempt(work);
  set((s) => ({ busy: s.busy.filter((k) => k !== key) }));
  return done;
}

const close = (key: string) => set((s) => ({ open: s.open.filter((k) => k !== key) }));

async function loadFolders(provider: string) {
  const folders = await during(provider, () => call<Folder[]>("provider.folders", { id: provider }));
  if (folders) set((s) => ({ shelves: { ...s.shelves, [provider]: { folders, secrets: {} } } }));
  else if (!get().shelves[provider]) close(provider);
}

async function loadSecrets(provider: string, folder: string) {
  const key = `${provider}/${folder}`;
  const secrets = await during(key, () => call<SecretSummary[]>("provider.secrets", { id: provider, folder }));
  if (!secrets) return close(key);
  set((s) => {
    const shelf = s.shelves[provider];
    if (!shelf) return s;
    return { shelves: { ...s.shelves, [provider]: { ...shelf, secrets: { ...shelf.secrets, [folder]: secrets } } } };
  });
}

export function toggle(provider: string, folder?: string) {
  const key = folder ? `${provider}/${folder}` : provider;
  if (get().open.includes(key)) return close(key);
  chooseById(provider);
  set((s) => ({ open: [...s.open, key] }));
  const shelf = get().shelves[provider];
  if (!folder && !shelf) void loadFolders(provider);
  if (folder && !shelf?.secrets[folder]) void loadSecrets(provider, folder);
}

export async function refresh(provider: string) {
  if (!get().open.includes(provider)) return toggle(provider);
  chooseById(provider);
  await loadFolders(provider);
  for (const key of get().open) {
    const [of, folder] = key.split("/");
    if (of === provider && folder) void loadSecrets(provider, folder);
  }
}

export type Row = { key: string; depth: number; provider: string } & (
  | { kind: "provider"; name: string; open: boolean }
  | { kind: "folder"; id: string; name: string; open: boolean }
  | { kind: "secret"; secret: SecretSummary }
  | { kind: "note"; text: string }
);

const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name, undefined, { numeric: true });

/**
 * What is visible of a provider. `found` takes the place of the folders while something is searched for, or says why
 * there is nothing.
 */
export function rowsOf(provider: Provider, state: State, found?: SecretSummary[] | string): Row[] {
  const shelf = state.shelves[provider.id];
  const open = state.open.includes(provider.id);
  const rows: Row[] = [
    { kind: "provider", key: provider.id, depth: 0, provider: provider.id, name: provider.name, open },
  ];
  const secret = (secret: SecretSummary, depth: number): Row => ({
    kind: "secret",
    key: `${provider.id}:${secret.id}`,
    depth,
    provider: provider.id,
    secret,
  });
  const note = (text: string): Row => ({ kind: "note", key: `${provider.id}:`, depth: 1, provider: provider.id, text });
  if (typeof found === "string") return [...rows, note(found)];
  if (found) return [...rows, ...found.map((s) => secret(s, 1))];
  if (!open || !shelf) return rows;
  const known = new Set(shelf.folders.map((f) => f.id));
  const inside = new Map<string | null, Folder[]>();
  for (const folder of shelf.folders) {
    // Someone may see a folder without seeing the one around it.
    const parent = folder.parent && known.has(folder.parent) ? folder.parent : null;
    inside.set(parent, [...(inside.get(parent) ?? []), folder]);
  }
  const walk = (parent: string | null, depth: number) => {
    for (const folder of (inside.get(parent) ?? []).sort(byName)) {
      const key = `${provider.id}/${folder.id}`;
      const isOpen = state.open.includes(key);
      rows.push({ kind: "folder", key, depth, provider: provider.id, id: folder.id, name: folder.name, open: isOpen });
      if (!isOpen) continue;
      walk(folder.id, depth + 1);
      const secrets = shelf.secrets[folder.id];
      for (const s of [...(secrets ?? [])].sort(byName)) rows.push(secret(s, depth + 1));
      if (secrets && !secrets.length && !inside.has(folder.id))
        rows.push({ kind: "note", key: `${key}:`, depth: depth + 1, provider: provider.id, text: "Empty" });
    }
  };
  walk(null, 1);
  if (!shelf.folders.length) rows.push(note("No folders. Use the filter."));
  return rows;
}

/** Something that could be an address with a password in it stays here. */
export const searchable = (query: string) => query.trim().length > 1 && !/[@:/\\]/.test(query);

/** Finds secrets without asking anyone for anything. `null` when that would need a sign-in first. */
export const search = (provider: string, query: string) =>
  call<SecretSummary[] | null>("provider.search", { id: provider, query: query.trim(), quiet: true });

export type LaunchOptions = { protocol?: Protocol; files?: boolean; proxy?: boolean; host?: string; save?: boolean };

async function prepare(provider: string, secret: SecretSummary, options: LaunchOptions) {
  const slow = setTimeout(() => toast(`Getting ${secret.name} from Secret Server.`), 700);
  const found = await during(`${provider}:${secret.id}`, () =>
    call<{ node: Node; files: boolean }>("provider.launch", { id: provider, secret: secret.id, ...options }),
  );
  clearTimeout(slow);
  return found;
}

export async function launch(provider: string, secret: SecretSummary, options: LaunchOptions = {}, side?: Side | null) {
  const found = await prepare(provider, secret, options);
  if (found) await open(found.node, { side, view: found.files ? "sftp" : undefined });
}

/** Opens the editor with everything that Secret Server knows about it. */
export async function saveAsConnection(provider: Provider, secret: SecretSummary) {
  const found = await prepare(provider.id, secret, { save: true });
  if (!found) return;
  const { name, protocol, host, port, auth, web } = found.node;
  // A secret of a shared vault cannot be used outside of it.
  const parent = provider.share ?? currentFolder();
  const blank = newNode("connection", parent, protocol);
  edit({ ...blank, name, host, port, auth, web: { ...blank.web, url: web.url } });
}

export async function copySecret(provider: string, secret: string, field: "username" | "password" | "totp") {
  copied(await attempt(() => call("provider.copy", { id: provider, secret, field })), field);
}
