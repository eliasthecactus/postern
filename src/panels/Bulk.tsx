import { useMemo, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { COLORS } from "../lib/model";
import { mayEdit, nameOf, shareAt } from "../lib/shares";
import { setStore, toast, useStore } from "../lib/store";
import { descendants, orderAt, pathOf } from "../lib/tree";
import type { Doc, Node } from "../lib/types";
import { Button, Modal, NumberField, SelectField, Switch, TextField } from "../ui/kit";
import { Access, Route } from "./Editor";

const TOPICS = {
  parent: "Folder",
  color: "Colour",
  login: "Login",
  via: "Route",
  port: "Port",
  addTags: "Add tags",
  dropTags: "Remove tags",
  favorite: "Favourite",
  record: "Record the output",
} as const;
type Topic = keyof typeof TOPICS;

const tagsOf = (text: string) => [
  ...new Set(
    text
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean),
  ),
];

/** What the chosen topics make of an entry. Everything else about it stays as it is. */
export function applied(node: Node, on: ReadonlySet<Topic>, to: Node, add: string, drop: string): Node {
  const next = { ...node };
  if (on.has("parent")) next.parent = to.parent;
  if (on.has("color")) next.color = to.color;
  if (on.has("login")) Object.assign(next, { auth: to.auth, ownAuth: to.ownAuth });
  if (on.has("via")) next.via = to.via;
  if (on.has("port") && node.kind === "connection") next.port = to.port;
  if (on.has("addTags")) next.tags = [...new Set([...next.tags, ...tagsOf(add)])];
  if (on.has("dropTags")) {
    const gone = new Set(tagsOf(drop).map((t) => t.toLowerCase()));
    next.tags = next.tags.filter((t) => !gone.has(t.toLowerCase()));
  }
  if (on.has("favorite") && node.kind === "connection") next.favorite = to.favorite;
  if (on.has("record") && node.kind === "connection")
    next.terminal = { ...node.terminal, logSession: to.terminal.logSession };
  return next;
}

export function Bulk() {
  const ids = useStore((s) => (s.status?.unlocked ? s.bulk : null));
  const doc = useStore((s) => s.doc);
  if (!ids || !doc) return null;
  const nodes = doc.nodes.filter((n) => ids.includes(n.id));
  return nodes.length ? <BulkEditor key={ids.join()} nodes={nodes} doc={doc} /> : null;
}

function BulkEditor({ nodes, doc }: { nodes: Node[]; doc: Doc }) {
  const [first] = nodes;
  const [draft, setDraft] = useState<Node>(() => ({
    ...first,
    id: "",
    kind: nodes.some((n) => n.kind === "connection") ? "connection" : "folder",
    auth: { mode: "inherit" },
    ownAuth: null,
    via: { mode: "inherit" },
    port: null,
    favorite: true,
    terminal: { ...first.terminal, logSession: true },
  }));
  const [on, setOn] = useState<ReadonlySet<Topic>>(new Set());
  const [add, setAdd] = useState("");
  const [drop, setDrop] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const change = (patch: Partial<Node>) => setDraft((n) => ({ ...n, ...patch }));
  const close = () => setStore({ bulk: null });

  // A login or a jump host has to be known to everyone who gets the entry, so one answer fits one vault only.
  const shares = [...new Set(nodes.map((n) => (n.remote ? null : n.share)))];
  const share = on.has("parent") ? shareAt(doc, draft.parent) : shares[0];
  const mixed = shares.length > 1 && !on.has("parent");
  const locked = nodes.some((n) => !mayEdit(doc, n.share));
  const machines = nodes.some((n) => n.remote);
  const topics = (Object.keys(TOPICS) as Topic[]).filter(
    (t) => !(mixed && (t === "login" || t === "via")) && !(machines && t === "parent"),
  );
  const folders = useMemo(() => {
    const blocked = new Set(nodes.flatMap((n) => [n.id, ...descendants(doc.nodes, n.id).map((d) => d.id)]));
    return doc.nodes
      .filter((n) => n.kind === "folder" && !n.remote && !n.platform && !blocked.has(n.id) && mayEdit(doc, n.share))
      .map((n) => ({ value: n.id, label: [...pathOf(doc.nodes, n), n.name].join(" / ") }))
      .sort((a, b) => a.label.localeCompare(b.label));
  }, [nodes, doc]);

  const save = async () => {
    setBusy(true);
    setError("");
    try {
      const base = orderAt(doc.nodes, draft.parent, null, true, new Set(nodes.map((n) => n.id)));
      const items = nodes.map((n, i) => ({
        ...applied(n, on, draft, add, drop),
        ...(on.has("parent") && n.parent !== draft.parent && { order: base + i }),
      }));
      await call("item.saveAll", { items });
      toast(`${nodes.length} entries changed.`, "ok");
      close();
    } catch (e) {
      setError(errorOf(e).message);
      setBusy(false);
    }
  };
  const part = { node: draft, change, doc, share: share ?? null, locked: false };
  const fields: Record<Topic, () => React.ReactNode> = {
    parent: () => (
      <>
        <SelectField
          label="Move to"
          value={draft.parent ?? ""}
          options={[{ value: "", label: "Top level" }, ...folders]}
          onChange={(parent) => change({ parent: parent || null })}
        />
        {share && nodes.some((n) => n.share !== share) && (
          <p className="note">Everyone in {nameOf(doc, share)} will have them, with the login that is saved in them.</p>
        )}
        {nodes.some((n) => n.share && n.share !== share) && (
          <p className="note">They disappear for everyone else in the shared vault that they are in now.</p>
        )}
      </>
    ),
    color: () => <Colors value={draft.color} onChange={(color) => change({ color })} />,
    login: () => <Access {...part} />,
    via: () => <Route {...part} />,
    port: () => (
      <NumberField
        label="Port"
        placeholder="The usual one"
        min={1}
        value={draft.port}
        onChange={(port) => change({ port })}
      />
    ),
    addTags: () => <TextField label="Tags to add" hint="Separated by commas." value={add} onChange={setAdd} />,
    dropTags: () => <TextField label="Tags to remove" hint="Separated by commas." value={drop} onChange={setDrop} />,
    favorite: () => (
      <Switch label="In the favourites" checked={draft.favorite} onChange={(favorite) => change({ favorite })} />
    ),
    record: () => (
      <Switch
        label="Record what the servers print"
        checked={draft.terminal.logSession}
        onChange={(logSession) => change({ terminal: { ...draft.terminal, logSession } })}
      />
    ),
  };
  return (
    <Modal label={`Edit ${nodes.length} entries`} onClose={close}>
      <form
        className="dialog"
        style={{ width: 580 }}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div className="head">
          <h2>Edit {nodes.length} entries</h2>
          <p className="muted">Only what you switch on is changed. The rest of each entry stays as it is.</p>
        </div>
        <div className="content bulk" style={{ maxHeight: "66vh" }}>
          {locked && <p className="note">You may not change all of these entries, so choose only your own.</p>}
          {topics.map((topic) => (
            <section key={topic} aria-label={TOPICS[topic]}>
              <label className="check">
                <input
                  type="checkbox"
                  checked={on.has(topic)}
                  onChange={(e) => {
                    const next = new Set(on);
                    if (e.target.checked) next.add(topic);
                    else next.delete(topic);
                    setOn(next);
                  }}
                />
                {TOPICS[topic]}
              </label>
              {on.has(topic) && <div className="stack">{fields[topic]()}</div>}
            </section>
          ))}
          {mixed && (
            <p className="note">
              These entries belong to different vaults (
              {shares.map((s) => (s ? nameOf(doc, s) : "your own")).join(", ")}
              ), so their logins and routes cannot be changed together.
            </p>
          )}
        </div>
        <div className="actions">
          <span className="grow" role="alert" style={{ color: "var(--bad)" }}>
            {error}
          </span>
          <Button onClick={close}>Cancel</Button>
          <Button type="submit" tone="primary" disabled={!on.size || busy || locked}>
            Change {nodes.length} entries
          </Button>
        </div>
      </form>
    </Modal>
  );
}

export function Colors({ value, onChange }: { value: string | null; onChange: (color: string | null) => void }) {
  return (
    <div className="field">
      <span className="label">Colour</span>
      <div className="colors">
        <button type="button" aria-label="No colour" aria-pressed={!value} onClick={() => onChange(null)} />
        {COLORS.map((c) => (
          <button
            key={c}
            type="button"
            aria-label={c}
            aria-pressed={value === c}
            style={{ "--tint": c } as React.CSSProperties}
            onClick={() => onChange(c)}
          />
        ))}
      </div>
    </div>
  );
}
