import { History, PanelsTopLeft, Pencil, Play, RefreshCw, Trash2, X } from "lucide-react";
import { useMemo, useState } from "react";
import { when } from "../lib/format";
import { PROTOCOLS, targetOf } from "../lib/model";
import { parseQuick } from "../lib/quick";
import {
  ask,
  attempt,
  createNode,
  deleteItems,
  getStore,
  nodesIn,
  open,
  openPanes,
  panesNow,
  saveItem,
  saveWorkspace,
  setStore,
  toast,
  useStore,
} from "../lib/store";
import type { Doc, Node, Pane, Workspace } from "../lib/types";
import { Arch, Button, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { nodeMenu } from "./Sidebar";

const named = (panes: Pane[], doc: Doc) => [...new Set(panes.flatMap((p) => nodesIn(p, doc.nodes)).map((n) => n.name))];

export const openWorkspace = (w: Workspace) => void openPanes(w.tabs);

function workspaceMenu(w: Workspace) {
  return [
    { label: "Open", icon: <Play size={14} />, run: () => openWorkspace(w) },
    {
      label: "Use the tabs of now instead",
      icon: <RefreshCw size={14} />,
      disabled: !panesNow().length,
      run: async () => {
        const tabs = panesNow();
        const message = "It then opens what is open now.";
        if ((await ask({ title: `Change ${w.name}?`, message, confirm: "Change" })) === null) return;
        await attempt(() => saveItem("workspaces", { ...w, tabs }));
      },
    },
    {
      label: "Rename…",
      icon: <Pencil size={14} />,
      run: async () => {
        const name = await ask({ title: "Rename", confirm: "Rename", input: { label: "Name", value: w.name } });
        if (name?.trim()) await attempt(() => saveItem("workspaces", { ...w, name: name.trim() }));
      },
    },
    null,
    {
      label: "Delete",
      icon: <Trash2 size={14} />,
      danger: true,
      run: () => void deleteItems("workspaces", [w.id], w.name),
    },
  ];
}

export function Home() {
  const doc = useStore((s) => s.doc);
  const temporary = useStore((s) => !!s.status?.temporary);
  const lastTabs = useStore((s) => s.lastTabs);
  const [text, setText] = useState("");
  const saveable = useStore((s) => !s.status?.temporary && s.tabs.length > 0);
  const quick = parseQuick(text);
  const favourites = useMemo(() => doc?.nodes.filter((n) => n.favorite && n.kind === "connection") ?? [], [doc]);
  const recent = useMemo(() => {
    const seen = new Set<string>();
    const list: { node: Node; at: number }[] = [];
    for (const entry of doc?.history ?? []) {
      const node = doc?.nodes.find((n) => n.id === entry.nodeId);
      if (!node || seen.has(node.id)) continue;
      seen.add(node.id);
      list.push({ node, at: entry.startedAt });
      if (list.length === 9) break;
    }
    return list;
  }, [doc]);
  if (!doc) return null;
  const door = (node: Node, detail: string) => (
    <button
      key={node.id}
      type="button"
      className="door"
      onClick={() => open(node)}
      onContextMenu={(e) => openMenu(e, nodeMenu(node, [node]))}
    >
      <Arch node={node} big />
      <span className="text">
        <span className="ellipsis">{node.name}</span>
        <span className="detail ellipsis">{detail}</span>
      </span>
    </button>
  );
  return (
    <div className="home">
      <div className="inner">
        <form
          className="quick"
          onSubmit={(e) => {
            e.preventDefault();
            if (quick) {
              open(quick);
              setText("");
            } else if (text.trim()) toast("Enter an address such as user@host, rdp://host or https://page.");
          }}
        >
          <input
            className="input"
            aria-label="Address to connect to"
            placeholder="user@host"
            value={text}
            autoFocus
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            onChange={(e) => setText(e.target.value)}
          />
          <Button type="submit" tone="primary" disabled={!quick}>
            {quick ? `Open ${PROTOCOLS[quick.protocol].label}` : "Connect"}
          </Button>
        </form>
        {lastTabs.length > 0 && (
          <div className="last-tabs" role="status">
            <History size={16} />
            <span className="grow ellipsis">
              {lastTabs.length === 1 ? "One tab was" : `${lastTabs.length} tabs were`} open last time:{" "}
              {named(lastTabs, doc).join(", ")}
            </span>
            <Button
              tone="primary"
              onClick={() => {
                const { lastTabs } = getStore();
                setStore({ lastTabs: [] });
                void openPanes(lastTabs);
              }}
            >
              Open them again
            </Button>
            <IconButton label="Not needed" onClick={() => setStore({ lastTabs: [] })}>
              <X size={15} />
            </IconButton>
          </div>
        )}
        {(doc.workspaces.length > 0 || saveable) && (
          <section>
            <h2>Workspaces</h2>
            <div className="doors">
              {doc.workspaces.map((w) => (
                <button
                  key={w.id}
                  type="button"
                  className="door"
                  onClick={() => openWorkspace(w)}
                  onContextMenu={(e) => openMenu(e, workspaceMenu(w))}
                >
                  <PanelsTopLeft size={20} className="icon" />
                  <span className="text">
                    <span className="ellipsis">{w.name}</span>
                    <span className="detail ellipsis">
                      {named(w.tabs, doc).join(", ") || "Its connections were deleted"}
                    </span>
                  </span>
                </button>
              ))}
            </div>
            {saveable && (
              <div className="row">
                <Button onClick={() => void saveWorkspace()}>Save the open tabs as a workspace…</Button>
              </div>
            )}
          </section>
        )}
        {favourites.length > 0 && (
          <section>
            <h2>Favourites</h2>
            <div className="doors">{favourites.map((n) => door(n, targetOf(n)))}</div>
          </section>
        )}
        {recent.length > 0 && (
          <section>
            <h2>Recent</h2>
            <div className="doors">{recent.map(({ node, at }) => door(node, when(at)))}</div>
          </section>
        )}
        {!favourites.length && !recent.length && (
          <section>
            <h2>
              {doc.nodes.length
                ? "Pick a connection on the left, or type an address above."
                : temporary
                  ? "Type an address above to connect"
                  : "Your vault is empty"}
            </h2>
            <div className="row">
              <Button onClick={() => createNode("connection")}>New connection</Button>
              <Button onClick={() => setStore({ section: "transfer" })}>Import from another tool</Button>
              <Button onClick={() => setStore({ section: "providers" })}>Set up a PAM system</Button>
            </div>
          </section>
        )}
      </div>
    </div>
  );
}
