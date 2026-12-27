// Files on servers and on this computer: copying, cutting and pasting between all of them.

import { create } from "zustand";
import { call } from "./bridge";
import { attempt, getStore, setStore, toast } from "./store";

/** Where files are: the view that shows a server, or `null` for this computer. */
export type Side = string | null;

/** A list of files on the screen. */
export type FilePanel = {
  side: Side;
  folder: () => string;
  focus: () => void;
  copy: () => void;
  paste: () => void;
  /** Files that were dropped on it, at a place on the screen. */
  take: (from: Side, paths: string[], x: number, y: number) => void;
};
/** By the name that the list has in the document, so that something can be dragged from any list to any other. */
export const panels = new Map<string, FilePanel>();
/** The list that something is being dragged over. */
export const useDragOver = create<{ over: string | null }>(() => ({ over: null }));
export const dragOver = (over: string | null) => useDragOver.setState({ over });

/** The session of a side right now. It changes with every new connection. */
export const sessionOf = (side: Side): string | null | undefined =>
  side === null ? null : (getStore().views[side]?.session ?? undefined);

export async function copyFiles(from: Side, sources: string[], to: Side, target: string, cut = false) {
  const [a, b] = [sessionOf(from), sessionOf(to)];
  if (a === undefined || b === undefined) {
    toast("The connection that these files are on has ended. Connect again first.", "bad");
    return false;
  }
  return !!(await attempt(async () => (await call("files.copy", { from: a, sources, to: b, target, cut }), true)));
}

/** Remembers files for pasting. Copied ones of this computer can be pasted in other programs too. */
export async function clipFiles(side: Side, paths: string[], cut: boolean) {
  const ok = await attempt(async () => {
    if (side === null) await call("files.take", { id: null, paths });
    else await call("clipboard.write", { text: paths.join("\n") });
    return true;
  });
  if (ok) setStore({ fileClip: { view: side, paths, cut } });
}

const same = (a: string[], b: string[]) =>
  a.length === b.length && [...a].sort().join("\n") === [...b].sort().join("\n");

/** Puts whatever was copied last into a folder: from a file list here, or from another program. */
export async function pasteFiles(to: Side, target: string) {
  const outside = (await attempt(() => call<string[]>("clipboard.files"))) ?? [];
  const clip = getStore().fileClip;
  if (outside.length && !(clip && clip.view === null && same(clip.paths, outside)))
    return copyFiles(null, outside, to, target);
  if (!clip) return toast("Copy some files first.");
  const done = await copyFiles(clip.view, clip.paths, to, target, clip.cut);
  // What was cut is somewhere else now.
  if (done && clip.cut) setStore({ fileClip: null });
}

/** The parts of a path, each with the path that leads there. Knows drives of Windows. */
export function crumbsOf(path: string): { name: string; path: string }[] {
  const drive = /^[A-Za-z]:\\/.exec(path)?.[0];
  const mark = drive ? "\\" : "/";
  const root = drive ? { name: drive, path: drive } : { name: "/", path: "/" };
  const names = path
    .slice(drive?.length ?? 1)
    .split(mark)
    .filter(Boolean);
  return [root, ...names.map((name, i) => ({ name, path: root.path + names.slice(0, i + 1).join(mark) }))];
}

/** Changes a panel could not know about by itself: everything that has ended and touched it. */
export const changesOf = (side: Side) => (s: ReturnType<typeof getStore>) =>
  s.transfers.filter((t) => {
    if (t.state === "running") return false;
    if (side !== null) return t.sessionIds.includes(s.views[side]?.session ?? "");
    return t.direction !== "upload" && t.direction !== "edit";
  }).length;
