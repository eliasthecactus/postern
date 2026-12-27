import {
  ArrowRight,
  ClipboardList,
  FileClock,
  FolderPlus,
  Home,
  KeyRound,
  Lock,
  PanelsTopLeft,
  Plus,
  Settings,
  ShieldCheck,
  SquareChevronRight,
  Trash2,
  Upload,
  Wifi,
} from "lucide-react";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { call } from "../lib/bridge";
import type { Side } from "../lib/layout";
import { PROTOCOLS, targetOf } from "../lib/model";
import { parseQuick } from "../lib/quick";
import { probe } from "../lib/reach";
import { choose, isTrusted, launch, search, searchable, secretServers, useSecrets } from "../lib/secrets";
import {
  activate,
  attempt,
  createNode,
  currentFolder,
  lock,
  open,
  saveWorkspace,
  setStore,
  useStore,
} from "../lib/store";
import { matches, pathOf } from "../lib/tree";
import type { Doc, Offer, SecretSummary } from "../lib/types";
import { Arch, Modal } from "../ui/kit";
import { useArmed } from "./Dialogs";
import { openWorkspace } from "./Home";
import { glowOf } from "./Workspace";

type Hit = { key: string; icon: ReactNode; label: string; tail: string; run: () => void };

/** Secrets that match. A Secret Server that would ask for a password first is only offered. */
function useSecretHits(doc: Doc | null, query: string, side: Side | null, offer?: Offer): Hit[] {
  const chosen = useSecrets((s) => s.chosen);
  const [found, setFound] = useState<{ query: string; by: Record<string, SecretSummary[] | null> }>({
    query: "",
    by: {},
  });
  const q = query.trim();
  const servers = useMemo(
    () => (searchable(q) ? secretServers(doc).filter((p) => !offer || p.id === offer.provider) : []),
    [doc, q, offer],
  );

  useEffect(() => {
    const asked = servers.filter((p) => isTrusted(p, chosen));
    if (!asked.length) return;
    let over = false;
    const timer = setTimeout(async () => {
      const lists = await Promise.all(asked.map(async (p) => [p.id, await search(p.id, q).catch(() => null)] as const));
      if (!over) setFound({ query: q, by: Object.fromEntries(lists) });
    }, 250);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [servers, chosen, q]);

  return useMemo(() => {
    const words = q.toLowerCase().split(/\s+/);
    return servers.flatMap((provider): Hit[] => {
      const { id, name } = provider;
      const list = found.by[id];
      if (list === null || !isTrusted(provider, chosen))
        return [
          {
            key: `sign-in:${id}`,
            icon: <ShieldCheck size={15} />,
            label: `Search in ${name}`,
            tail: provider.share ? "Shared vault" : "Sign in",
            run: async () => {
              choose(provider);
              if (await attempt(() => call("provider.search", { id, query: q })))
                setStore({ palette: { side, query: q, offer } });
            },
          },
        ];
      // Until the answer to these words is here, only what fits them of the answer before. Enter takes the first one.
      const fits = (s: SecretSummary) => found.query === q || words.every((w) => s.name.toLowerCase().includes(w));
      return (list ?? [])
        .filter((s) => s.launch && fits(s))
        .slice(0, 20)
        .map((s) => ({
          key: `${id}:${s.id}`,
          icon: <KeyRound size={15} />,
          label: s.name,
          tail: s.path || name,
          run: () => void launch(id, s, {}, side),
        }));
    });
  }, [servers, found, chosen, q, side, offer]);
}

export function Palette() {
  // An answer can arrive after the vault was locked.
  const palette = useStore((s) => (s.status?.unlocked ? s.palette : null));
  // A new offer starts afresh, and does not land under a finger that is on its way to Enter.
  const key = palette?.offer ? JSON.stringify(palette.offer) : "";
  return palette ? <Finder key={key} side={palette.side} start={palette.query ?? ""} offer={palette.offer} /> : null;
}

function Finder({ side, start, offer }: { side: Side | null; start: string; offer?: Offer }) {
  const doc = useStore((s) => s.doc);
  const tabs = useStore((s) => s.tabs);
  const views = useStore((s) => s.views);
  const temporary = useStore((s) => !!s.status?.temporary);
  const [query, setQuery] = useState(start);
  const secrets = useSecretHits(doc, query, side, offer);
  const armed = useArmed();
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const close = () => setStore({ palette: null });

  const hits = useMemo(() => {
    const q = query.trim();
    if (offer && q) return secrets;
    if (offer)
      return offer.secrets.map((s, i) => ({
        key: s.id,
        icon: <KeyRound size={15} />,
        label: s.name,
        tail: i === 0 && offer.host ? offer.host : s.path,
        run: () => void launch(offer.provider, s, i === 0 && offer.host ? { host: offer.host } : {}),
      }));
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
      for (const w of doc?.workspaces ?? [])
        if (q && w.name.toLowerCase().includes(q.toLowerCase()))
          found.push({
            key: w.id,
            icon: <PanelsTopLeft size={15} />,
            label: w.name,
            tail: "Workspace",
            run: () => openWorkspace(w),
          });
      const actions: [string, ReactNode, () => void][] = [
        ["New connection", <Plus key="i" size={15} />, () => createNode("connection", currentFolder())],
        ["New folder", <FolderPlus key="i" size={15} />, () => createNode("folder", currentFolder())],
        ["Start page", <Home key="i" size={15} />, () => setStore({ active: null, section: null })],
        ["Check which hosts answer", <Wifi key="i" size={15} />, () => void probe()],
        ["Credentials", <KeyRound key="i" size={15} />, () => setStore({ section: "credentials" })],
        ["PAM and password managers", <ShieldCheck key="i" size={15} />, () => setStore({ section: "providers" })],
        ["Snippets", <ClipboardList key="i" size={15} />, () => setStore({ section: "snippets" })],
        [
          "Run on many servers",
          <SquareChevronRight key="i" size={15} />,
          () => setStore({ runner: { ids: [], body: "" } }),
        ],
        ["Save the open tabs as a workspace", <PanelsTopLeft key="i" size={15} />, () => void saveWorkspace()],
        ["Recordings", <FileClock key="i" size={15} />, () => setStore({ section: "recordings" })],
        ["Trash", <Trash2 key="i" size={15} />, () => setStore({ section: "trash" })],
        ["Import and export", <Upload key="i" size={15} />, () => setStore({ section: "transfer" })],
        ["Settings", <Settings key="i" size={15} />, () => setStore({ section: "appearance" })],
        [temporary ? "Leave" : "Lock", <Lock key="i" size={15} />, () => void lock()],
      ];
      for (const [label, icon, run] of actions) {
        if (q && label.toLowerCase().includes(q.toLowerCase())) found.push({ key: label, icon, label, tail: "", run });
      }
    }
    // These arrive later, and must not push away what Enter is about to open.
    return [...found, ...secrets];
  }, [query, doc, tabs, views, side, temporary, secrets, offer]);

  const selected = Math.min(at, hits.length - 1);
  // biome-ignore lint/correctness/useExhaustiveDependencies: scrolls when the selection moves
  useEffect(() => {
    // `scrollIntoView` returns a promise in newer browsers, which must not become the effect's clean-up.
    list.current?.querySelector(".hit.on")?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  const run = (hit?: Hit) => {
    if (hit && (armed || !offer)) {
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
          // A key that was held down before this opened is an answer to something else.
          else if (e.key === "Enter") offer && e.repeat ? undefined : run(hits[selected]);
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
          placeholder={
            offer ? "Search for another secret" : side ? "Open beside this session" : "Connection, address or command"
          }
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setAt(0);
          }}
        />
        {offer && (
          <p className="note offer">
            {offer.sure
              ? "This was launched on the website of Secret Server. Press Enter to connect."
              : "A website asked for a launch, but did not say of which secret. You used these last."}
          </p>
        )}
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
              {offer
                ? "No secret found."
                : query
                  ? "No match. Type an address such as user@host to connect right away."
                  : "Your connections appear here."}
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}
