import { ChevronRight, CircleCheck, CircleX, Copy, LoaderCircle, RotateCcw, SquareTerminal } from "lucide-react";
import { useMemo, useState } from "react";
import { call } from "../lib/bridge";
import { targetOf } from "../lib/model";
import { answersFor } from "../lib/snippets";
import { attempt, copyText, open, setStore, toast, useStore } from "../lib/store";
import { matches, pathOf } from "../lib/tree";
import type { Doc, Node, RunAnswer } from "../lib/types";
import { Button, IconButton, Modal, NumberField, SelectField, TextArea } from "../ui/kit";

/** Runs a command on many servers at once and collects what they answer. */
export function Runner() {
  const runner = useStore((s) => (s.status?.unlocked ? s.runner : null));
  const doc = useStore((s) => s.doc);
  return runner && doc ? <RunnerDialog doc={doc} start={runner} /> : null;
}

function RunnerDialog({ doc, start }: { doc: Doc; start: { ids: string[]; body: string } }) {
  const servers = useMemo(
    () =>
      doc.nodes
        .filter((n) => n.kind === "connection" && (n.protocol === "ssh" || n.protocol === "sftp"))
        .map((n) => ({ node: n, path: pathOf(doc.nodes, n).join(" / ") }))
        .sort((a, b) => a.path.localeCompare(b.path) || a.node.name.localeCompare(b.node.name)),
    [doc],
  );
  const [chosen, setChosen] = useState<ReadonlySet<string>>(
    () => new Set(start.ids.filter((id) => servers.some((s) => s.node.id === id))),
  );
  const [body, setBody] = useState(start.body);
  const [seconds, setSeconds] = useState<number | null>(60);
  const [filter, setFilter] = useState("");
  const [run, setRun] = useState<{ id: string; ids: string[]; body: string } | null>(null);
  const [starting, setStarting] = useState(false);
  const shown = servers.filter(({ node, path }) => !filter || matches(node, path, filter));
  const all = shown.length > 0 && shown.every(({ node }) => chosen.has(node.id));

  const flip = (ids: string[], on: boolean) => {
    const next = new Set(chosen);
    for (const id of ids) on ? next.add(id) : next.delete(id);
    setChosen(next);
  };
  const begin = async (ids: string[]) => {
    const answers = await answersFor("Run on many servers", body);
    if (!answers) return;
    setStarting(true);
    const id = await attempt(() => call<string>("snippet.run", { ids, body, answers, seconds: seconds ?? 60 }));
    if (id) setRun({ id, ids, body });
    setStarting(false);
  };
  const close = () => {
    if (run) {
      // Closing the window is no reason to leave commands running that nobody watches.
      void call("snippet.stop", { id: run.id }).catch(() => {});
      setStore((s) => ({ runs: Object.fromEntries(Object.entries(s.runs).filter(([id]) => id !== run.id)) }));
    }
    setStore({ runner: null });
  };
  if (run)
    return (
      <Results doc={doc} run={run} onBack={() => setRun(null)} onAgain={(ids) => void begin(ids)} onClose={close} />
    );
  return (
    <Modal label="Run on many servers" onClose={close}>
      <form
        className="editor runner"
        onSubmit={(e) => {
          e.preventDefault();
          void begin([...chosen]);
        }}
      >
        <div className="head">
          <h2>Run on many servers</h2>
        </div>
        <div className="content">
          {doc.snippets.length > 0 && (
            <SelectField
              label="Snippet"
              value={doc.snippets.find((s) => s.body === body)?.id ?? ""}
              options={[{ value: "", label: "None" }, ...doc.snippets.map((s) => ({ value: s.id, label: s.name }))]}
              onChange={(id) => setBody(doc.snippets.find((s) => s.id === id)?.body ?? "")}
            />
          )}
          <TextArea
            label="Command"
            mono
            rows={3}
            placeholder="uptime"
            value={body}
            onChange={setBody}
            hint="{host}, {port}, {username}, {domain} and {name} are filled in for each server. {ask:Service} asks you once. Nobody can answer questions, so a command that asks for something ends."
          />
          <div className="servers">
            <div className="row">
              <label className="check grow">
                <input
                  type="checkbox"
                  aria-label="All servers in the list"
                  checked={all}
                  onChange={(e) =>
                    flip(
                      shown.map(({ node }) => node.id),
                      e.target.checked,
                    )
                  }
                />
                {chosen.size === 1 ? "One server" : `${chosen.size} servers`}
              </label>
              <input
                className="input"
                aria-label="Filter servers"
                placeholder="Filter"
                value={filter}
                spellCheck={false}
                onChange={(e) => setFilter(e.target.value)}
              />
            </div>
            <div className="results">
              {shown.map(({ node, path }) => (
                <label key={node.id} className="check">
                  <input
                    type="checkbox"
                    checked={chosen.has(node.id)}
                    onChange={(e) => flip([node.id], e.target.checked)}
                  />
                  <span className="ellipsis">{node.name}</span>
                  <span className="faint ellipsis">{path || targetOf(node)}</span>
                </label>
              ))}
              {!shown.length && <div className="empty">No SSH connection found.</div>}
            </div>
          </div>
          <NumberField label="Give up after (seconds)" min={1} max={86400} value={seconds} onChange={setSeconds} />
        </div>
        <div className="actions">
          <span className="grow" />
          <Button onClick={close}>Cancel</Button>
          <Button type="submit" tone="primary" disabled={!chosen.size || !body.trim() || starting}>
            Run on {chosen.size}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

const ORDER = { failed: 0, cancelled: 1, running: 2, done: 3 };

function Results(props: {
  doc: Doc;
  run: { id: string; ids: string[]; body: string };
  onBack: () => void;
  onAgain: (ids: string[]) => void;
  onClose: () => void;
}) {
  const { doc, run } = props;
  const state = useStore((s) => s.runs[run.id]);
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
  const answers = run.ids
    .map((id) => ({
      node: doc.nodes.find((n) => n.id === id),
      answer: state?.answers[id] ?? ({ id: run.id, nodeId: id, state: "running" } as RunAnswer),
    }))
    .filter((a): a is { node: Node; answer: RunAnswer } => !!a.node)
    .sort((a, b) => ORDER[a.answer.state] - ORDER[b.answer.state]);
  const count = (s: RunAnswer["state"]) => answers.filter((a) => a.answer.state === s).length;
  const bad = answers.filter((a) => a.answer.state === "failed" || a.answer.state === "cancelled");
  const text = () =>
    answers
      .map(({ node, answer }) =>
        [`== ${node.name}`, answer.output?.trimEnd(), answer.message].filter(Boolean).join("\n"),
      )
      .join("\n\n");
  return (
    <Modal label="Answers of the servers" onClose={props.onClose}>
      <div className="editor runner">
        <div className="head">
          <div className="grow">
            <h2>
              {[
                count("running") && `${count("running")} running`,
                count("done") && `${count("done")} done`,
                bad.length && `${bad.length} failed`,
              ]
                .filter(Boolean)
                .join(", ")}
            </h2>
            <p className="muted mono ellipsis">{run.body}</p>
          </div>
        </div>
        <div className="content answers" role="log" aria-label="Answers">
          {answers.map(({ node, answer }) => {
            const { output, message } = answer;
            const shut = closed.has(node.id);
            return (
              <section key={node.id} data-state={answer.state}>
                <div className="row">
                  <button
                    type="button"
                    className="row grow"
                    aria-expanded={!shut}
                    onClick={() => {
                      const next = new Set(closed);
                      if (!next.delete(node.id)) next.add(node.id);
                      setClosed(next);
                    }}
                  >
                    <ChevronRight size={14} className={`chevron ${shut ? "" : "open"}`} />
                    {answer.state === "running" ? (
                      <LoaderCircle size={15} className="turning" />
                    ) : answer.state === "done" ? (
                      <CircleCheck size={15} className="ok" />
                    ) : (
                      <CircleX size={15} className="bad" />
                    )}
                    <span className="ellipsis">{node.name}</span>
                    {message && <span className="muted ellipsis">{message}</span>}
                  </button>
                  {output && (
                    <IconButton label={`Copy the answer of ${node.name}`} small onClick={() => void copyText(output)}>
                      <Copy size={14} />
                    </IconButton>
                  )}
                  <IconButton
                    label={`Open a terminal on ${node.name}`}
                    small
                    onClick={() => {
                      props.onClose();
                      void open(node);
                    }}
                  >
                    <SquareTerminal size={14} />
                  </IconButton>
                </div>
                {!shut && output && (
                  <pre className="selectable">
                    {output.trimEnd()}
                    {answer.cut && "\n… and more. Run it on this server alone to see everything."}
                  </pre>
                )}
              </section>
            );
          })}
        </div>
        <div className="actions">
          <Button onClick={() => void copyText(text(), "All answers copied.")}>
            <Copy size={14} />
            Copy all
          </Button>
          {state?.over && bad.length > 0 && (
            <Button onClick={() => props.onAgain(bad.map((a) => a.node.id))}>
              <RotateCcw size={14} />
              Again on the {bad.length} that failed
            </Button>
          )}
          <span className="grow" />
          {state?.over ? (
            <Button onClick={props.onBack}>Another command</Button>
          ) : (
            <Button
              tone="danger"
              onClick={() => {
                void attempt(() => call("snippet.stop", { id: run.id }));
                toast("Stopping. What already ran on a server is not undone.");
              }}
            >
              Stop
            </Button>
          )}
          <Button tone="primary" onClick={props.onClose}>
            Close
          </Button>
        </div>
      </div>
    </Modal>
  );
}
