import {
  ArrowRight,
  ClipboardList,
  FolderPlus,
  Home,
  KeyRound,
  Lock,
  Plus,
  Settings,
  ShieldCheck,
  Upload,
  Wifi,
} from "lucide-react";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { PROTOCOLS, targetOf } from "../lib/model";
import { parseQuick } from "../lib/quick";
import { probe } from "../lib/reach";
import { activate, createNode, currentFolder, lock, open, setStore, useStore } from "../lib/store";
import { matches, pathOf } from "../lib/tree";
import { Arch, Modal } from "../ui/kit";
import { glowOf } from "./Workspace";

type Hit = { key: string; icon: ReactNode; label: string; tail: string; run: () => void };

export function Palette() {
  const palette = useStore((s) => s.palette);
  return palette ? <Finder side={palette.side} /> : null;
}

function Finder({ side }: { side: "left" | "right" | "top" | "bottom" | null }) {
  const doc = useStore((s) => s.doc);
  const tabs = useStore((s) => s.tabs);
  const views = useStore((s) => s.views);
  const temporary = useStore((s) => !!s.status?.temporary);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const close = () => setStore({ palette: null });

  const hits = useMemo(() => {
    const q = query.trim();
    const found: Hit[] = [];
    const quick = parseQuick(q);
    if (quick)
      found.push({
        key: "quick",
        icon: <Arch node={quick} />,
        label: `Connect to ${quick.name}`,
        tail: PROTOCOLS[quick.protocol].label,
        run: () => open(quick, { side }),
      });
    if (!side) {
      for (const tab of tabs) {
        const view = views[tab.focus];
        if (view && q && matches(view.node, "", q))
          found.push({
            key: tab.id,
            icon: <Arch node={view.node} glow={glowOf(view)} />,
            label: view.node.name,
            tail: "Go to tab",
            run: () => activate(tab.id),
          });
      }
    }
    const nodes = doc?.nodes ?? [];
    const order = new Map((doc?.history ?? []).map((h, i) => [h.nodeId, -i] as const).reverse());
    const rank = (id: string) => order.get(id) ?? Number.NEGATIVE_INFINITY;
    nodes
      .filter((n) => n.kind === "connection" && (!side || !["web", "app"].includes(n.protocol)))
      .map((n) => ({ n, path: pathOf(nodes, n).join(" / ") }))
      .filter(({ n, path }) => !q || matches(n, path, q))
      .sort((a, b) => {
        const starts = (x: typeof a) => Number(!!q && x.n.name.toLowerCase().startsWith(q.toLowerCase()));
        return starts(b) - starts(a) || (rank(b.n.id) > rank(a.n.id) ? 1 : -1);
      })
      .slice(0, 40)
      .forEach(({ n, path }) => {
        found.push({
          key: n.id,
          icon: <Arch node={n} />,
          label: n.name,
          tail: path || targetOf(n),
          run: () => open(n, { side }),
        });
      });
    if (!side) {
      const actions: [string, ReactNode, () => void][] = [
        ["New connection", <Plus key="i" size={15} />, () => createNode("connection", currentFolder())],
        ["New folder", <FolderPlus key="i" size={15} />, () => createNode("folder", currentFolder())],
        ["Start page", <Home key="i" size={15} />, () => setStore({ active: null, section: null })],
        ["Check which hosts answer", <Wifi key="i" size={15} />, () => void probe()],
        ["Credentials", <KeyRound key="i" size={15} />, () => setStore({ section: "credentials" })],
        ["PAM and password managers", <ShieldCheck key="i" size={15} />, () => setStore({ section: "providers" })],
        ["Snippets", <ClipboardList key="i" size={15} />, () => setStore({ section: "snippets" })],
        ["Import and export", <Upload key="i" size={15} />, () => setStore({ section: "transfer" })],
        ["Settings", <Settings key="i" size={15} />, () => setStore({ section: "appearance" })],
        [temporary ? "Leave" : "Lock", <Lock key="i" size={15} />, () => void lock()],
      ];
      for (const [label, icon, run] of actions) {
        if (q && label.toLowerCase().includes(q.toLowerCase())) found.push({ key: label, icon, label, tail: "", run });
      }
    }
    return found;
  }, [query, doc, tabs, views, side, temporary]);

  const selected = Math.min(at, hits.length - 1);
  // biome-ignore lint/correctness/useExhaustiveDependencies: scrolls when the selection moves
  useEffect(() => {
    // `scrollIntoView` returns a promise in newer browsers, which must not become the effect's clean-up.
    list.current?.querySelector(".hit.on")?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  const run = (hit?: Hit) => {
    if (hit) {
      close();
      hit.run();
    }
  };
  return (
    <Modal label="Connect" onClose={close}>
      <div
        className="palette"
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") setAt(Math.min(hits.length - 1, selected + 1));
          else if (e.key === "ArrowUp") setAt(Math.max(0, selected - 1));
          else if (e.key === "Enter") run(hits[selected]);
          else return;
          e.preventDefault();
        }}
      >
        <input
          className="input"
          autoFocus
          role="combobox"
          aria-expanded
          aria-controls="hits"
          aria-label="Search connections, or type an address"
          spellCheck={false}
          placeholder={side ? "Open beside this session" : "Connection, address or command"}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setAt(0);
          }}
        />
        <div ref={list} id="hits" className="hits" role="listbox">
          {hits.map((hit, i) => (
            <div
              key={hit.key}
              role="option"
              aria-selected={i === selected}
              tabIndex={-1}
              className={`hit ${i === selected ? "on" : ""}`}
              onPointerMove={() => i !== at && setAt(i)}
              onClick={() => run(hit)}
            >
              {hit.icon}
              <span className="ellipsis">{hit.label}</span>
              <span className="tail ellipsis">{hit.tail}</span>
              {i === selected && <ArrowRight size={14} />}
            </div>
          ))}
          {!hits.length && (
            <div className="empty">
              {query
                ? "No match. Type an address such as user@host to connect right away."
                : "Your connections appear here."}
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}
