import { useEffect } from "react";
import { call, inApp } from "./lib/bridge";
import { isMac, shortcut } from "./lib/keys";
import { probe } from "./lib/reach";
import {
  activate,
  closeTab,
  createNode,
  currentFolder,
  focusedView,
  getStore,
  handles,
  lock,
  patchSettings,
  refreshPlatforms,
  setStore,
  typePassword,
  ui,
  useStore,
  useUi,
} from "./lib/store";
import { checkForUpdate } from "./lib/update";
import { Bulk } from "./panels/Bulk";
import { Ask, Prompts, Toasts, Transfers } from "./panels/Dialogs";
import { Editor } from "./panels/Editor";
import { FullScreen, toggleFullscreen } from "./panels/FullScreen";
import { Home } from "./panels/Home";
import { LockScreen } from "./panels/LockScreen";
import { Palette } from "./panels/Palette";
import { Runner } from "./panels/Runner";
import { SettingsPage } from "./panels/Settings";
import { NewShare } from "./panels/Shares";
import { Sidebar } from "./panels/Sidebar";
import { Tabs } from "./panels/Tabs";
import { StatusBar, Workspace } from "./panels/Workspace";
import { Boundary } from "./ui/Boundary";
import { MenuHost } from "./ui/menu";

const dark = matchMedia("(prefers-color-scheme: dark)");

function useTheme(theme: "system" | "dark" | "light") {
  useEffect(() => {
    const apply = () => {
      document.documentElement.dataset.theme = theme === "system" ? (dark.matches ? "dark" : "light") : theme;
    };
    apply();
    dark.addEventListener("change", apply);
    return () => dark.removeEventListener("change", apply);
  }, [theme]);
}

function onShortcut(e: KeyboardEvent) {
  const key = shortcut(e);
  if (!key || !getStore().doc) return;
  const { tabs, active } = getStore();
  const step = (by: number) => {
    const at = tabs.findIndex((t) => t.id === active);
    const next = tabs[(at + by + tabs.length) % tabs.length];
    if (next) activate(next.id);
  };
  const actions: Record<string, () => void> = {
    k: () => setStore({ palette: { side: null } }),
    t: () => setStore({ palette: { side: null } }),
    n: () => createNode("connection", currentFolder()),
    w: () => {
      if (getStore().section) setStore({ section: null });
      else if (active) void closeTab(active);
    },
    f: () => {
      const find = handles.get(focusedView()?.id ?? "")?.find;
      if (find && !getStore().section) find();
      else document.querySelector<HTMLInputElement>(".sidebar .search input")?.focus();
    },
    d: () => {
      if (active) setStore({ palette: { side: "right" } });
    },
    e: () => {
      if (active) setStore({ palette: { side: "bottom" } });
    },
    p: () => {
      const view = focusedView();
      if (view?.kind === "terminal" && view.state === "connected" && (view.password || view.nodeId))
        typePassword(view.id);
    },
    b: () => void patchSettings({ ui: { sidebarHidden: !ui().sidebarHidden } }),
    l: () => void lock(),
    enter: () => toggleFullscreen(),
    "[": () => step(-1),
    "]": () => step(1),
    ",": () => setStore({ section: "appearance" }),
    "+": () => void patchSettings({ ui: { fontSize: Math.min(48, ui().fontSize + 1) } }),
    "-": () => void patchSettings({ ui: { fontSize: Math.max(6, ui().fontSize - 1) } }),
    "0": () => void patchSettings({ ui: { fontSize: 13 } }),
  };
  if (/^[1-9]$/.test(key))
    actions[key] = () => {
      const tab = key === "9" ? tabs.at(-1) : tabs[Number(key) - 1];
      if (tab) activate(tab.id);
    };
  const action = actions[key];
  if (!action) return;
  e.preventDefault();
  e.stopPropagation();
  action();
}

export function App() {
  const status = useStore((s) => s.status);
  const doc = useStore((s) => s.doc);
  const section = useStore((s) => s.section);
  const active = useStore((s) => s.active);
  const view = useStore((s) => {
    const tab = s.tabs.find((t) => t.id === s.active);
    return tab ? s.views[tab.focus] : undefined;
  });
  const fullscreen = useStore((s) => s.fullscreen);
  const settings = useUi();
  const unlocked = !!status?.unlocked && !!doc;
  useTheme(settings.theme);

  useEffect(() => {
    document.documentElement.style.setProperty("--side", `${settings.sidebarWidth}px`);
  }, [settings.sidebarWidth]);

  useEffect(() => {
    let last = 0;
    const active = () => {
      // The lock counts from the last sign of life. One message every ten seconds is enough for that.
      if (Date.now() - last < 10_000) return;
      last = Date.now();
      void call("app.activity").catch(() => {});
    };
    const events = ["pointerdown", "keydown", "wheel"] as const;
    for (const name of events) addEventListener(name, active, { capture: true, passive: true });
    addEventListener("keydown", onShortcut);
    // The web view's own menu offers "Reload", which would end every session.
    const menu = (e: Event) => {
      if (!(e.target as HTMLElement).closest?.("input, textarea")) e.preventDefault();
    };
    addEventListener("contextmenu", menu);
    return () => {
      for (const name of events) removeEventListener(name, active, { capture: true });
      removeEventListener("keydown", onShortcut);
      removeEventListener("contextmenu", menu);
    };
  }, []);

  const loaded = !!status;
  useEffect(() => {
    if (!loaded || !ui().checkUpdates) return;
    void checkForUpdate(true);
    const timer = setInterval(() => void checkForUpdate(true), 6 * 60 * 60 * 1000);
    return () => clearInterval(timer);
  }, [loaded]);

  useEffect(() => {
    if (!unlocked || !settings.probeHosts) return;
    void probe(true);
    const timer = setInterval(() => document.visibilityState === "visible" && void probe(true), 60_000);
    return () => clearInterval(timer);
  }, [unlocked, settings.probeHosts]);

  useEffect(() => {
    if (!unlocked) return;
    // Back to where someone was before the lock.
    const view = focusedView();
    if (view && !getStore().section) requestAnimationFrame(() => handles.get(view.id)?.focus());
    refreshPlatforms();
    const timer = setInterval(refreshPlatforms, 5 * 60_000);
    return () => clearInterval(timer);
  }, [unlocked]);

  if (!status) return null;
  const mac = inApp && isMac ? "mac" : "";
  return (
    <div style={{ height: "100%" }} className={mac}>
      {!unlocked && <LockScreen status={status} />}
      {/* Hidden, not removed: sessions keep running while the vault is locked. */}
      <div
        className={`app ${settings.sidebarHidden || fullscreen ? "bare" : ""} ${fullscreen ? "alone" : ""} ${mac}`}
        style={unlocked ? undefined : { display: "none" }}
      >
        {!settings.sidebarHidden && (
          <Boundary what="The sidebar" onReset={() => setStore({ filter: "" })}>
            <Sidebar />
          </Boundary>
        )}
        <main className="main">
          <Tabs bare={settings.sidebarHidden} />
          <div
            className="grow"
            data-sessions
            style={{ position: "relative", minHeight: 0, display: "flex", flexDirection: "column" }}
          >
            <Workspace />
            {active && view && <StatusBar view={view} />}
            {!active && !section && <Home />}
            <Boundary what="This page" onReset={() => setStore({ section: null })}>
              <SettingsPage />
            </Boundary>
          </div>
        </main>
      </div>
      {unlocked && <FullScreen />}
      <Transfers />
      <Toasts />
      <MenuHost />
      <Boundary
        what="This dialog"
        onReset={() =>
          setStore({ editing: null, bulk: null, runner: null, palette: null, question: null, sharing: null })
        }
      >
        <Editor />
        <Bulk />
        <Runner />
        <NewShare />
        <Palette />
        <Prompts />
        <Ask />
      </Boundary>
    </div>
  );
}
