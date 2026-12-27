import { CheckCircle2, CircleAlert, Info, ShieldAlert, ShieldQuestion, X } from "lucide-react";
import { useEffect, useState } from "react";
import { call } from "../lib/bridge";
import { bytes } from "../lib/format";
import { attempt, dismissToast, type Question, setStore, useStore } from "../lib/store";
import type { PendingPrompt } from "../lib/types";
import { Button, IconButton, Modal, SecretField, SelectField, TextField } from "../ui/kit";

/** Questions from the engine, one at a time. */
export function Prompts() {
  const pending = useStore((s) => s.prompts[0]);
  if (!pending) return null;
  const reply = (answer: unknown) => {
    setStore((s) => ({ prompts: s.prompts.filter((p) => p !== pending) }));
    void attempt(() => call("prompt.reply", { id: pending.id, answer }));
  };
  switch (pending.prompt.type) {
    case "fields":
      return <Fields key={pending.id} prompt={pending.prompt} reply={reply} />;
    case "confirm":
      return <Confirm key={pending.id} prompt={pending.prompt} reply={reply} />;
    case "choice":
      return <Choice key={pending.id} prompt={pending.prompt} reply={reply} />;
    case "identity":
      return <Identity key={pending.id} prompt={pending.prompt} reply={reply} />;
  }
}

/** Questions can follow each other. A double click on one must not approve the next one unread. */
export function useArmed(): boolean {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setArmed(true), 500);
    return () => clearTimeout(timer);
  }, []);
  return armed;
}

type Of<T extends PendingPrompt["prompt"]["type"]> = {
  prompt: Extract<PendingPrompt["prompt"], { type: T }>;
  reply: (answer: unknown) => void;
};

function Fields({ prompt, reply }: Of<"fields">) {
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(prompt.fields.map((f) => [f.name, f.value])),
  );
  const first = prompt.fields.findIndex((f) => !f.value);
  const missing = prompt.fields.some((f) => !f.optional && !values[f.name]);
  return (
    <Modal label={prompt.title} onClose={() => reply(null)}>
      <form
        className="dialog"
        onSubmit={(e) => {
          e.preventDefault();
          if (!missing) reply(values);
        }}
      >
        <div className="head">
          <h2>{prompt.title}</h2>
          {prompt.message && <p className="muted selectable">{prompt.message}</p>}
        </div>
        <div className="content">
          {prompt.fields.map((f, i) =>
            f.options.length ? (
              <SelectField
                key={f.name}
                label={f.label}
                value={values[f.name] ?? ""}
                options={f.options.map((value) => ({ value, label: value }))}
                onChange={(v) => setValues({ ...values, [f.name]: v })}
              />
            ) : f.secret ? (
              <SecretField
                key={f.name}
                label={f.label}
                autoFocus={i === first}
                value={{ $secret: values[f.name] ?? "" }}
                onChange={(v) => setValues({ ...values, [f.name]: String(v.$secret || "") })}
              />
            ) : (
              <TextField
                key={f.name}
                label={f.optional ? `${f.label} (optional)` : f.label}
                autoFocus={i === first}
                value={values[f.name] ?? ""}
                onChange={(v) => setValues({ ...values, [f.name]: v })}
              />
            ),
          )}
        </div>
        <div className="actions">
          <Button onClick={() => reply(null)}>Cancel</Button>
          <Button type="submit" tone="primary" disabled={missing}>
            Continue
          </Button>
        </div>
      </form>
    </Modal>
  );
}

function Confirm({ prompt, reply }: Of<"confirm">) {
  const armed = useArmed();
  return (
    <Modal label={prompt.title} onClose={() => reply(null)}>
      <div className="dialog">
        <div className="head">
          <h2>{prompt.title}</h2>
          <p className="muted">{prompt.message}</p>
        </div>
        <div className="content">
          <div className="fingerprint lines selectable">{prompt.detail}</div>
        </div>
        <div className="actions">
          <Button autoFocus onClick={() => reply(null)}>
            Cancel
          </Button>
          <Button tone="primary" disabled={!armed} onClick={() => reply(true)}>
            {prompt.confirm}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

/** One of several ways to go on. Closing it is the answer that changes nothing. */
function Choice({ prompt, reply }: Of<"choice">) {
  const armed = useArmed();
  return (
    <Modal label={prompt.title} onClose={() => reply(null)}>
      <div className="dialog" style={{ width: 480 }}>
        <div className="head">
          <h2>{prompt.title}</h2>
          <p className="muted">{prompt.message}</p>
        </div>
        {prompt.detail && (
          <div className="content">
            <div className="fingerprint lines selectable">{prompt.detail}</div>
          </div>
        )}
        <div className="actions wrap">
          <Button autoFocus onClick={() => reply(null)}>
            Cancel
          </Button>
          <span className="grow" />
          {prompt.choices.map(({ value, label }) => (
            <Button key={value} disabled={!armed} onClick={() => reply(value)}>
              {label}
            </Button>
          ))}
        </div>
      </div>
    </Modal>
  );
}

function Identity({ prompt, reply }: Of<"identity">) {
  const changed = prompt.known.length > 0;
  const [sure, setSure] = useState(false);
  const ready = useArmed() && (!changed || sure);
  const key = prompt.scheme === "ssh" ? "host key" : "certificate";
  const name = `${prompt.host}:${prompt.port}`;
  return (
    <Modal label={changed ? `The ${key} has changed` : `First connection to ${name}`} onClose={() => reply(null)}>
      <div className="dialog" style={{ width: 500 }}>
        <div className="head">
          <h2>{changed ? `The ${key} of ${name} has changed` : `First connection to ${name}`}</h2>
          {!changed && (
            <p className="muted">
              Compare this fingerprint with one you got from the server's administrator. It is remembered, and you are
              warned if it ever changes.
            </p>
          )}
        </div>
        <div className="content">
          {changed && (
            <div className="warning">
              <ShieldAlert size={18} />
              <span>
                Someone may be intercepting this connection. The server may also have been reinstalled. Ask before you
                go on: your password would be sent to whoever answers.
              </span>
            </div>
          )}
          <div className="fingerprint selectable">
            {changed && "Now: "}
            {prompt.algorithm} {prompt.fingerprint}
            {changed &&
              prompt.known.map((k) => (
                <div key={k} className="faint">
                  Before: {k}
                </div>
              ))}
          </div>
          {prompt.detail && (
            <p className="muted row">
              <ShieldQuestion size={15} />
              {prompt.detail}
            </p>
          )}
          {changed && (
            <label className="row">
              <input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />I know why it changed
            </label>
          )}
        </div>
        <div className="actions">
          <Button autoFocus onClick={() => reply(null)}>
            Cancel
          </Button>
          <Button disabled={!ready} onClick={() => reply({ decision: "once" })}>
            Just this once
          </Button>
          <Button tone={changed ? "danger" : "primary"} disabled={!ready} onClick={() => reply({ decision: "always" })}>
            {changed ? "Replace the old one" : "Trust and connect"}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

/** The app's own questions. */
export function Ask() {
  const question = useStore((s) => s.question);
  return question ? <AskDialog key={question.id} question={question} /> : null;
}

function AskDialog({ question }: { question: Question }) {
  const [text, setText] = useState(question.input?.value ?? "");
  const answer = (value: string | null) => {
    setStore({ question: null });
    question.resolve(value);
  };
  return (
    <Modal label={question.title} onClose={() => answer(null)}>
      <form
        className="dialog"
        style={{ width: 400 }}
        onSubmit={(e) => {
          e.preventDefault();
          answer(text);
        }}
      >
        <div className="head">
          <h2>{question.title}</h2>
          {question.message && <p className="muted">{question.message}</p>}
        </div>
        {question.input && (
          <div className="content">
            <TextField
              label={question.input.label}
              type={question.input.secret ? "password" : "text"}
              value={text}
              onChange={setText}
              autoFocus
            />
          </div>
        )}
        <div className="actions">
          <Button onClick={() => answer(null)}>Cancel</Button>
          <Button type="submit" autoFocus={!question.input} tone={question.danger ? "danger" : "primary"}>
            {question.confirm}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

export function Toasts() {
  const toasts = useStore((s) => s.toasts);
  return (
    <div className="toasts" role="status" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast ${t.tone}`}>
          {t.tone === "ok" ? (
            <CheckCircle2 size={16} />
          ) : t.tone === "bad" ? (
            <CircleAlert size={16} />
          ) : (
            <Info size={16} />
          )}
          <span className="grow selectable">{t.text}</span>
          {t.action && (
            <Button
              tone="quiet"
              onClick={() => {
                dismissToast(t.id);
                t.action?.run();
              }}
            >
              {t.action.label}
            </Button>
          )}
          <IconButton label="Dismiss" small onClick={() => dismissToast(t.id)}>
            <X size={13} />
          </IconButton>
        </div>
      ))}
    </div>
  );
}

export function Transfers() {
  const transfers = useStore((s) => s.transfers);
  if (!transfers.length) return null;
  const running = transfers.some((t) => t.state === "running");
  return (
    <div className="transfers" aria-label="Transfers">
      <div className="row">
        <h3 className="grow">{running ? "Copying" : "Finished"}</h3>
        <IconButton
          label="Clear finished transfers"
          small
          onClick={() => setStore((s) => ({ transfers: s.transfers.filter((t) => t.state === "running") }))}
        >
          <X size={13} />
        </IconButton>
      </div>
      {transfers.slice(-5).map((t) => {
        const share = t.state === "done" ? 1 : t.total ? Math.min(1, t.done / t.total) : 0;
        const state = {
          running: t.total ? `${bytes(t.done)} of ${bytes(t.total)}` : bytes(t.done),
          done: bytes(t.done),
          failed: "Failed",
          cancelled: "Stopped",
        }[t.state];
        return (
          <div key={t.id} className="transfer">
            <div className="row">
              <span className="ellipsis grow">{t.name}</span>
              <span className="faint" title={t.message || undefined}>
                {state}
              </span>
              {t.state === "running" && (
                <IconButton
                  label={`Stop copying ${t.name}`}
                  small
                  onClick={() => void attempt(() => call("files.stop", { id: t.id }))}
                >
                  <X size={13} />
                </IconButton>
              )}
            </div>
            <div className="meter">
              <div style={{ width: `${share * 100}%`, background: t.state === "failed" ? "var(--bad)" : undefined }} />
            </div>
          </div>
        );
      })}
    </div>
  );
}
