// Things only the desktop app can do, with plain stand-ins for the development browser.

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { inApp } from "./bridge";
import { ask } from "./store";

type Filter = { name: string; extensions: string[] };

const typed = async (title: string, value = "") =>
  (await ask({ title, confirm: "OK", input: { label: "Path", value } })) || null;

export async function pickFile(title: string, filters?: Filter[]): Promise<string | null> {
  return inApp ? openDialog({ title, filters, multiple: false }) : typed(title);
}

export async function pickFiles(title: string): Promise<string[]> {
  if (inApp) return (await openDialog({ title, multiple: true })) ?? [];
  const path = await typed(title);
  return path ? [path] : [];
}

export async function pickFolder(title: string): Promise<string | null> {
  return inApp ? openDialog({ title, directory: true }) : typed(title);
}

export async function pickSave(title: string, defaultPath: string, filters?: Filter[]): Promise<string | null> {
  return inApp ? saveDialog({ title, defaultPath, filters }) : typed(title, defaultPath);
}

export function openLink(url: string) {
  // Links can come from terminal output, so nothing but web pages is opened.
  if (!/^https?:\/\//i.test(url)) return;
  if (inApp) void openUrl(url);
  else window.open(url, "_blank", "noopener");
}

export async function setFullscreen(on: boolean) {
  if (inApp) await getCurrentWindow().setFullscreen(on);
  else if (on) await document.documentElement.requestFullscreen();
  else if (document.fullscreenElement) await document.exitFullscreen();
}

/** Tells when the window leaves full screen in another way, such as the green button of macOS. */
export function onFullscreen(handler: (full: boolean) => void) {
  let was = false;
  // Getting there takes a moment, with changes of the size on the way.
  const look = async () => {
    const full = inApp ? await getCurrentWindow().isFullscreen() : !!document.fullscreenElement;
    if (full !== was) handler(full);
    was = full;
  };
  const changed = () => void look();
  for (const name of ["resize", "fullscreenchange"]) addEventListener(name, changed);
  changed();
  return () => {
    for (const name of ["resize", "fullscreenchange"]) removeEventListener(name, changed);
  };
}

/** Files dragged in from the desktop. Returns a function that stops listening. */
export function onFileDrop(
  handler: (
    event:
      | { type: "leave" }
      | { type: "over"; x: number; y: number }
      | { type: "drop"; paths: string[]; x: number; y: number },
  ) => void,
) {
  if (!inApp) return () => {};
  const stop = getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type === "leave") return handler({ type: "leave" });
    const scale = window.devicePixelRatio;
    const at = { x: payload.position.x / scale, y: payload.position.y / scale };
    handler(payload.type === "drop" ? { type: "drop", paths: payload.paths, ...at } : { type: "over", ...at });
  });
  return () => void stop.then((off) => off());
}

export type { Update };
export const findUpdate = (): Promise<Update | null> => (inApp ? check() : Promise.resolve(null));
export const restart = relaunch;
