import { useMemo, useState } from "react";
import { when } from "../lib/format";
import { PROTOCOLS, targetOf } from "../lib/model";
import { parseQuick } from "../lib/quick";
import { createNode, open, setStore, toast, useStore } from "../lib/store";
import type { Node } from "../lib/types";
import { Arch, Button } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { nodeMenu } from "./Sidebar";

export function Home() {
  const doc = useStore((s) => s.doc);
  const temporary = useStore((s) => !!s.status?.temporary);
  const [text, setText] = useState("");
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
