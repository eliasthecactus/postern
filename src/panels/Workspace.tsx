import {
  ArrowLeftRight,
  Circle,
  CircleStop,
  ClipboardCopy,
  ClipboardList,
  ClipboardPaste,
  FolderTree,
  Info,
  Keyboard,
  KeyRound,
  Maximize,
  PanelBottom,
  PanelRight,
  Radio,
  RefreshCw,
  Search,
  Square,
  X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { duration } from "../lib/format";
import { isMac, keyHint } from "../lib/keys";
import { dividers, type Rect, rects, resize, viewsIn } from "../lib/layout";
import { typeSnippet } from "../lib/snippets";
import {
  activate,
  attempt,
  close,
  copyLogin,
  getStore,
  handles,
  open,
  patchTab,
  reconnect,
  setStore,
  type Tab,
  toast,
  typePassword,
  useStore,
  type View,
} from "../lib/store";
import { Boundary } from "../ui/Boundary";
import { Arch, Button, type Glow, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { FilesView } from "../views/FilesView";
import { GuacamoleView } from "../views/GuacamoleView";
import { RdpView } from "../views/RdpView";
import { TerminalView } from "../views/TerminalView";
import { TunnelView } from "../views/TunnelView";
import { VncView } from "../views/VncView";
import { dragSession } from "./drop";
import { toggleFullscreen } from "./FullScreen";

export const glowOf = (view?: View): Glow =>
  !view
    ? ""
    : view.state === "connected"
      ? "lit"
      : view.state === "connecting"
        ? "busy"
        : view.state === "failed"
          ? "failed"
          : "";

const place = (r: Rect) => ({
  left: `${r.x * 100}%`,
  top: `${r.y * 100}%`,
  width: `${r.w * 100}%`,
  height: `${r.h * 100}%`,
});

/** All sessions stay mounted side by side and only move, so a terminal never loses its screen. */
export function Workspace() {
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.active);
  const views = useStore((s) => s.views);
  const drop = useStore((s) => s.drop);
  const fullscreen = useStore((s) => s.fullscreen);
  const box = useRef<HTMLDivElement>(null);
  const tab = tabs.find((t) => t.id === active);
  // The order must not follow the tabs: moving a node in the document would reset scroll positions.
  const all = tabs
    .flatMap((t) => [...rects(t.layout)].map(([id, rect]) => ({ id, rect, tab: t })))
    .sort((a, b) => a.id.localeCompare(b.id));
  const split = tab && !fullscreen ? viewsIn(tab.layout).length > 1 : false;
  return (
    <div ref={box} className="workspace" data-workspace>
      {all.map(({ id, rect, tab: owner }) => {
        const view = views[id];
        if (!view) return null;
        const focused = owner.id === active && owner.focus === id;
        const visible = fullscreen ? focused : owner.id === active;
        return (
          <section
            key={id}
            data-pane={id}
            aria-label={view.node.name}
            style={place(fullscreen && focused ? { x: 0, y: 0, w: 1, h: 1 } : rect)}
            className={`pane ${visible ? "" : "hidden"} ${focused ? "focused" : ""}`}
            onPointerDownCapture={() => {
              if (!focused) patchTab(owner.id, { focus: id });
            }}
          >
            {split && visible && (
              <div
                className="pane-head"
                title="Drag to move this pane"
                onPointerDown={(e) => dragSession(e, view.node.name, { view: id })}
              >
                <Arch node={view.node} glow={glowOf(view)} />
                <span className="name ellipsis grow">{view.node.name}</span>
                <IconButton label="Close pane" small onClick={() => close([id])}>
                  <X size={13} />
                </IconButton>
              </div>
            )}
            <div className="body">
              <Boundary what="This session">
                <Body view={view} visible={visible} />
              </Boundary>
              <Obstacle view={view} />
            </div>
          </section>
        );
      })}
      {drop?.box && <div className="drop-zone" style={drop.box} />}
      {tab &&
        !fullscreen &&
        dividers(tab.layout).map((d) => <DividerHandle key={d.path} divider={d} tab={tab} box={box} />)}
    </div>
  );
}

function Body({ view, visible }: { view: View; visible: boolean }) {
  switch (view.kind) {
    case "rdp":
      return <RdpView view={view} />;
    case "vnc":
      return <VncView view={view} />;
    case "guacamole":
      return <GuacamoleView view={view} />;
    case "files":
      return <FilesView view={view} visible={visible} />;
    case "tunnel":
      return <TunnelView view={view} />;
    default:
      return <TerminalView view={view} visible={visible} />;
  }
}

/** What stands between the user and the session: connecting, refused, or over. */
function Obstacle({ view }: { view: View }) {
  if (view.state === "connected") return null;
  if (view.state === "connecting") {
    if (view.kind === "tunnel") return null;
    return (
      <div className="overlay">
        <div className="card" style={{ alignItems: "center", textAlign: "center" }}>
          <Arch node={view.node} glow="busy" big />
          <h2>{view.message || "Connecting"}</h2>
          <p className="muted">{view.node.name}</p>
          <Button onClick={() => close([view.id])}>Cancel</Button>
        </div>
      </div>
    );
  }
  const ended = view.state === "closed";
  const actions = (
    <>
      <Button onClick={() => close([view.id])}>Close tab</Button>
      <Button tone="primary" onClick={() => reconnect(view.id)}>
        <RefreshCw size={14} />
        Connect again
      </Button>
    </>
  );
  // It ended behind the lock, or was about to connect again there.
  const waiting = view.code === "locked";
  // A terminal's last output is often the explanation, so it stays readable.
  if (view.kind === "terminal" && view.since > 0) {
    return (
      <div className="overlay slim">
        <div className="bar" role="status">
          <span className="grow">{ended ? "The session has ended." : view.message}</span>
          {actions}
        </div>
      </div>
    );
  }
  return (
    <div className="overlay">
      <div className="card" role="status">
        <Arch node={view.node} glow={ended ? "" : "failed"} big />
        <h2>{ended ? "Disconnected" : waiting ? "Waiting" : `No connection to ${view.node.name}`}</h2>
        {view.message && <p className="message selectable">{view.message}</p>}
        <div className="row">{actions}</div>
      </div>
    </div>
  );
}

function DividerHandle({
  divider,
  tab,
  box,
}: {
  divider: ReturnType<typeof dividers>[number];
  tab: Tab;
  box: React.RefObject<HTMLDivElement | null>;
}) {
  const { dir, rect, at, path } = divider;
  const style =
    dir === "row"
      ? { left: `${at * 100}%`, top: `${rect.y * 100}%`, height: `${rect.h * 100}%` }
      : { top: `${at * 100}%`, left: `${rect.x * 100}%`, width: `${rect.w * 100}%` };
  return (
    <div
      className={`divider ${dir}`}
      style={style}
      role="separator"
      aria-orientation={dir === "row" ? "vertical" : "horizontal"}
      onDoubleClick={() => patchTab(tab.id, { layout: resize(tab.layout, path, 0.5) })}
      onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
      onPointerMove={(e) => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId) || !box.current) return;
        const area = box.current.getBoundingClientRect();
        const ratio =
          dir === "row"
            ? ((e.clientX - area.left) / area.width - rect.x) / rect.w
            : ((e.clientY - area.top) / area.height - rect.y) / rect.h;
        const layout = getStore().tabs.find((t) => t.id === tab.id)?.layout;
        if (layout) patchTab(tab.id, { layout: resize(layout, path, ratio) });
      }}
    />
  );
}

export function StatusBar({ view }: { view: View }) {
  const broadcast = useStore((s) => s.broadcast);
  const snippets = useStore((s) => s.doc?.snippets);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const { node, kind, state } = view;
  const live = state === "connected";
  const screen = kind === "rdp" || kind === "vnc" || kind === "guacamole";
  const ssh = node.protocol === "ssh" || node.protocol === "sftp";
  const label = { connecting: "Connecting", connected: "Connected", closed: "Closed", failed: "Failed" }[state];
  const splitTo = (side: "right" | "bottom") => setStore({ palette: { side } });
  const recorded = async () => {
    if (view.session) await attempt(() => call("session.record", { id: view.session, on: !view.recording }));
  };
  const act = handles.get(view.id);
  const typeClipboard = async () => {
    const text = await attempt(() => call<string>("clipboard.read"));
    if (text) handles.get(view.id)?.type?.(text);
    handles.get(view.id)?.focus();
  };
  return (
    <footer className="statusbar">
      <span className="state">
        <span className={`lamp ${state}`} />
        {label}
      </span>
      <span className="ellipsis grow">
        {view.username && <>{view.username} on </>}
        {node.host || node.name}
        {live && view.since > 0 && <span className="faint"> · {duration(now / 1000 - view.since)}</span>}
      </span>
      {view.recording && (
        <span className="recording" title="What the server prints is being recorded">
          <Circle size={9} fill="currentColor" />
          Recording
        </span>
      )}
      {live && ssh && kind !== "files" && (
        <IconButton label="Browse files" small onClick={() => open(node, { ...view.as, view: "sftp", side: "right" })}>
          <FolderTree size={14} />
        </IconButton>
      )}
      {live && ssh && kind !== "tunnel" && node.ssh.forwards.length > 0 && (
        <IconButton label="Tunnels" small onClick={() => open(node, { view: "tunnel" })}>
          <ArrowLeftRight size={14} />
        </IconButton>
      )}
      {live && screen && (
        <IconButton
          label="Send Ctrl+Alt+Del"
          small
          onClick={() => handles.get(view.id)?.keys?.(["ControlLeft", "AltLeft", "Delete"])}
        >
          <Keyboard size={14} />
        </IconButton>
      )}
      {live && screen && (
        <IconButton
          label="Clipboard"
          small
          onClick={(e) =>
            openMenu(e, [
              {
                label: "Copy there (Ctrl+C)",
                icon: <ClipboardCopy size={14} />,
                disabled: !act?.copy,
                run: () => act?.copy?.(),
              },
              {
                label: "Paste there (Ctrl+V)",
                icon: <ClipboardPaste size={14} />,
                disabled: !act?.paste,
                run: () => act?.paste?.(),
              },
              null,
              {
                label: "Type the clipboard as keystrokes",
                icon: <Keyboard size={14} />,
                run: () => void typeClipboard(),
              },
            ])
          }
        >
          <ClipboardPaste size={14} />
        </IconButton>
      )}
      {live && (kind === "terminal" || screen) && (node.id || view.password) && (
        <IconButton
          label={kind === "terminal" ? `Type the password (${keyHint("P")})` : "Type the stored password"}
          small
          onClick={() => typePassword(view.id)}
        >
          <KeyRound size={14} />
        </IconButton>
      )}
      {live && kind === "terminal" && (
        <>
          <IconButton
            label="Snippets"
            small
            onClick={(e) =>
              openMenu(e, [
                ...(snippets ?? []).map((s) => ({ label: s.name, run: () => void typeSnippet(view.id, s) })),
                (snippets?.length ?? 0) > 0 && null,
                {
                  label: "Run on many servers…",
                  run: () => setStore({ runner: { ids: node.id && ssh ? [node.id] : [], body: "" } }),
                },
                { label: "Manage snippets…", run: () => setStore({ section: "snippets" }) },
              ])
            }
          >
            <ClipboardList size={14} />
          </IconButton>
          <IconButton label="Find" small onClick={() => handles.get(view.id)?.find?.()}>
            <Search size={14} />
          </IconButton>
          <IconButton
            label="Type into all panes of this tab"
            small
            on={broadcast}
            onClick={() => {
              setStore({ broadcast: !broadcast });
              if (!broadcast) toast("What you type now goes to every terminal in this tab.");
            }}
          >
            <Radio size={14} />
          </IconButton>
        </>
      )}
      <IconButton label="Split right" small onClick={() => splitTo("right")}>
        <PanelRight size={14} />
      </IconButton>
      <IconButton label="Split down" small onClick={() => splitTo("bottom")}>
        <PanelBottom size={14} />
      </IconButton>
      <IconButton
        label={`Only this session, full screen (${keyHint(isMac ? "↩" : "Enter")})`}
        small
        onClick={() => toggleFullscreen(true)}
      >
        <Maximize size={13} />
      </IconButton>
      <IconButton
        label="More"
        small
        onClick={(e) =>
          openMenu(e, [
            ...(node.id
              ? [
                  { label: "Copy user name", run: () => void copyLogin(node.id, "username") },
                  { label: "Copy password", run: () => void copyLogin(node.id, "password") },
                  { label: "Copy one-time code", run: () => void copyLogin(node.id, "totp") },
                  null,
                ]
              : []),
            live &&
              kind === "terminal" && {
                label: view.recording ? "Stop recording" : "Record the output",
                icon: view.recording ? <CircleStop size={14} /> : <Circle size={14} />,
                run: () => void recorded(),
              },
            { label: "Connect again", icon: <RefreshCw size={14} />, run: () => reconnect(view.id) },
            {
              label: "Close",
              icon: <Square size={14} />,
              run: () => {
                const tab = getStore().tabs.find((t) => viewsIn(t.layout).includes(view.id));
                if (tab) activate(tab.id, view.id);
                void close([view.id]);
              },
            },
          ])
        }
      >
        <Info size={14} />
      </IconButton>
    </footer>
  );
}
