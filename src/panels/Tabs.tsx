import {
  Copy,
  Home,
  PanelLeftOpen,
  PanelRight,
  PanelsTopLeft,
  Plus,
  RefreshCw,
  SquareSplitHorizontal,
  X,
} from "lucide-react";
import { useEffect, useRef } from "react";
import { keyHint } from "../lib/keys";
import { rects, viewsIn } from "../lib/layout";
import {
  activate,
  close,
  closeTab,
  dock,
  getStore,
  open,
  patchSettings,
  reconnect,
  saveWorkspace,
  setStore,
  type Tab,
  undock,
  useStore,
} from "../lib/store";
import { Arch, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { dragSession } from "./drop";
import { glowOf } from "./Workspace";

export function Tabs({ bare }: { bare: boolean }) {
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.active);
  const views = useStore((s) => s.views);
  const drop = useStore((s) => s.drop);
  const strip = useRef<HTMLDivElement>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: runs when the active tab changes
  useEffect(() => {
    strip.current?.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active]);

  const menu = (e: React.MouseEvent, tab: Tab) => {
    const view = views[tab.focus];
    if (!view) return;
    const others = tabs.filter((t) => t !== tab);
    openMenu(e, [
      {
        label: "Duplicate",
        icon: <Copy size={14} />,
        run: () => open(view.node, { view: view.kind === "files" ? "sftp" : undefined }),
      },
      { label: "Connect again", icon: <RefreshCw size={14} />, run: () => reconnect(view.id) },
      null,
      others.length > 0 &&
        tab.id !== active && {
          label: "Show beside the current tab",
          icon: <PanelRight size={14} />,
          run: () => {
            const into = getStore().tabs.find((t) => t.id === active);
            if (into) dock({ tab: tab.id }, into.focus, "right");
          },
        },
      {
        label: "Split right",
        icon: <PanelRight size={14} />,
        hint: tab.id === active ? keyHint("D") : undefined,
        run: () => {
          activate(tab.id);
          setStore({ palette: { side: "right" } });
        },
      },
      rects(tab.layout).size > 1 && {
        label: "Move this pane to its own tab",
        icon: <SquareSplitHorizontal size={14} />,
        run: () => undock(tab.focus),
      },
      null,
      { label: "Close", icon: <X size={14} />, hint: keyHint("W"), run: () => void closeTab(tab.id) },
      others.length > 0 && {
        label: "Close the others",
        run: () => void close(others.flatMap((t) => viewsIn(t.layout))),
      },
      null,
      {
        label: "Save all tabs as a workspace…",
        icon: <PanelsTopLeft size={14} />,
        disabled: !!getStore().status?.temporary,
        run: () => void saveWorkspace(),
      },
    ]);
  };

  return (
    <div className="tabbar" data-tauri-drag-region>
      {bare && (
        <span className="lead">
          <IconButton
            label={`Show sidebar (${keyHint("B")})`}
            onClick={() => patchSettings({ ui: { sidebarHidden: false } })}
          >
            <PanelLeftOpen size={15} />
          </IconButton>
        </span>
      )}
      <span className="lead">
        <IconButton label="Start page" on={active === null} onClick={() => setStore({ active: null, section: null })}>
          <Home size={15} />
        </IconButton>
      </span>
      <div ref={strip} className="tabs" role="tablist" data-tabs>
        {tabs.map((tab) => {
          const view = views[tab.focus];
          if (!view) return null;
          const ids = viewsIn(tab.layout);
          const names = [...new Set(ids.map((id) => views[id]?.node.name))].join(" + ");
          const fresh = tab.id !== active && ids.some((id) => views[id]?.unread);
          return (
            <div
              key={tab.id}
              data-tab={tab.id}
              role="tab"
              aria-selected={tab.id === active}
              tabIndex={0}
              title={names}
              className={`tab ${tab.id === active ? "active" : ""} ${drop?.tab === tab.id ? "drop" : ""}`}
              onClick={() => activate(tab.id)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") activate(tab.id);
              }}
              onAuxClick={(e) => {
                if (e.button === 1) void closeTab(tab.id);
              }}
              onPointerDown={(e) => dragSession(e, names, { tab: tab.id })}
              onContextMenu={(e) => menu(e, tab)}
            >
              <Arch node={view.node} glow={glowOf(view)} />
              <span className="ellipsis grow">{names}</span>
              {fresh && <span className="fresh" title="New output" />}
              <IconButton
                label={`Close ${names}`}
                small
                onClick={(e) => {
                  e.stopPropagation();
                  void closeTab(tab.id);
                }}
              >
                <X size={13} />
              </IconButton>
            </div>
          );
        })}
      </div>
      <span className="lead">
        <IconButton label={`Connect (${keyHint("K")})`} onClick={() => setStore({ palette: { side: null } })}>
          <Plus size={16} />
        </IconButton>
      </span>
      <span className="drag" data-tauri-drag-region />
    </div>
  );
}
