import { Copy, Home, PanelLeftOpen, PanelRight, Plus, RefreshCw, SquareSplitHorizontal, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { keyHint } from "../lib/keys";
import { rects, type Side, sideAt, viewsIn } from "../lib/layout";
import {
  activate,
  close,
  closeTab,
  dock,
  getStore,
  moveTab,
  open,
  patchSettings,
  reconnect,
  setStore,
  type Tab,
  undock,
  useStore,
} from "../lib/store";
import { startDrag, under } from "../ui/drag";
import { Arch, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { glowOf } from "./Workspace";

type Target = { kind: "tab"; id: string | null } | { kind: "pane"; id: string; side: Side; box: React.CSSProperties };

/** The half of a pane a dragged tab would take. */
function dropBox(pane: DOMRect, side: Side): React.CSSProperties {
  const half = {
    left: { width: pane.width / 2 },
    right: { left: pane.left + pane.width / 2, width: pane.width / 2 },
    top: { height: pane.height / 2 },
    bottom: { top: pane.top + pane.height / 2, height: pane.height / 2 },
  }[side];
  return { position: "fixed", left: pane.left, top: pane.top, width: pane.width, height: pane.height, ...half };
}

export function Tabs({ bare }: { bare: boolean }) {
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.active);
  const views = useStore((s) => s.views);
  const [target, setTarget] = useState<Target | null>(null);
  const strip = useRef<HTMLDivElement>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: runs when the active tab changes
  useEffect(() => {
    strip.current?.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active]);

  const drag = (e: React.PointerEvent, tab: Tab, name: string) => {
    if ((e.target as HTMLElement).closest("button")) return;
    let current: Target | null = null;
    startDrag(e, {
      label: name,
      onMove(x, y) {
        const over = under(x, y, "tab");
        const pane = under(x, y, "pane");
        if (over) current = { kind: "tab", id: over.dataset.tab! };
        else if (under(x, y, "tabs")) current = { kind: "tab", id: null };
        else if (pane && !viewsIn(tab.layout).includes(pane.dataset.pane!)) {
          const box = pane.getBoundingClientRect();
          const side = sideAt(x - box.left, y - box.top, box.width, box.height);
          current = { kind: "pane", id: pane.dataset.pane!, side, box: dropBox(box, side) };
        } else current = null;
        setTarget(current);
      },
      onDrop() {
        if (current?.kind === "tab") moveTab(tab.id, current.id);
        if (current?.kind === "pane") dock(tab.id, current.id, current.side);
      },
      onEnd: () => setTarget(null),
    });
  };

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
            if (into) dock(tab.id, into.focus, "right");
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
              className={`tab ${tab.id === active ? "active" : ""} ${target?.kind === "tab" && target.id === tab.id ? "drop" : ""}`}
              onClick={() => activate(tab.id)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") activate(tab.id);
              }}
              onAuxClick={(e) => {
                if (e.button === 1) void closeTab(tab.id);
              }}
              onPointerDown={(e) => drag(e, tab, names)}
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
      {target?.kind === "pane" && <div className="drop-zone" style={target.box} />}
    </div>
  );
}
