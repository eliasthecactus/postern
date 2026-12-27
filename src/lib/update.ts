import { create } from "zustand";
import { inApp } from "./bridge";
import { findUpdate, restart, type Update } from "./platform";
import { attempt } from "./store";

type State = { found: Update | null; phase: "idle" | "checking" | "current" | "loading" | "ready"; progress: number };

export const useUpdate = create<State>(() => ({ found: null, phase: "idle", progress: 0 }));

/** Quiet checks run at start. Without a network they simply find nothing. */
export async function checkForUpdate(quiet: boolean) {
  if (!inApp || ["checking", "loading", "ready"].includes(useUpdate.getState().phase)) return;
  useUpdate.setState({ phase: "checking" });
  const look = async () => {
    const found = await findUpdate();
    useUpdate.setState({ found, phase: found ? "idle" : "current" });
  };
  if (quiet) await look().catch(() => useUpdate.setState({ phase: "idle" }));
  else if ((await attempt(async () => (await look(), true))) === undefined) useUpdate.setState({ phase: "idle" });
}

/** Downloads the update, checks its signature and installs it. The new version starts after `restart`. */
export async function installUpdate() {
  const { found } = useUpdate.getState();
  if (!found) return;
  let total = 0;
  let done = 0;
  useUpdate.setState({ phase: "loading", progress: 0 });
  const installed = await attempt(async () => {
    await found.downloadAndInstall((e) => {
      if (e.event === "Started") total = e.data.contentLength ?? 0;
      if (e.event === "Progress") done += e.data.chunkLength;
      if (total) useUpdate.setState({ progress: done / total });
    });
    return true;
  });
  useUpdate.setState({ phase: installed ? "ready" : "idle" });
}

export { restart };
