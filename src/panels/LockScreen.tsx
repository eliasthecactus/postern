import { Fingerprint, LaptopMinimal } from "lucide-react";
import { useEffect, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { pickFile, pickSave } from "../lib/platform";
import { attempt, openTemporary, reloadStatus, useStore } from "../lib/store";
import type { Status } from "../lib/types";
import { serveWanted } from "../lib/wanted";
import { Button, Segmented, TextField } from "../ui/kit";

const VAULT = [{ name: "Postern vault", extensions: ["postern"] }];

/** A rough guide only: length counts for far more than symbols. */
export function strength(password: string): { score: number; text: string } {
  const kinds = [/[a-z]/, /[A-Z]/, /\d/, /[^\w]/].filter((r) => r.test(password)).length;
  const distinct = new Set(password).size;
  const score = Math.min(1, (Math.min(password.length, distinct * 2) * (1 + kinds * 0.12)) / 26);
  if (password.length < 10) return { score: score * 0.6, text: "At least 10 characters." };
  if (score < 0.62) return { score, text: "Usable. A few more words would make it strong." };
  return { score, text: "Strong." };
}

const nameOf = (path: string) =>
  path
    .split(/[\\/]/)
    .pop()
    ?.replace(/\.postern$/, "") ?? "";

const sessions = (n: number) => (n === 1 ? "One session" : `${n} sessions`);

/** Goes on without a vault, and does what the command line asked for. */
const goWithout = async () => {
  if (await openTemporary()) await serveWanted();
};

export function LockScreen({ status }: { status: Status }) {
  const running = useStore((s) => Object.values(s.views).filter((v) => v.state === "connected").length);
  const wanted = useStore((s) => s.wanted[0]);
  const others = useStore((s) => s.sessionsOf !== null && s.sessionsOf !== status.vaultPath) && running > 0;
  const [mode, setMode] = useState<"unlock" | "create">(status.vaultExists ? "unlock" : "create");
  useEffect(() => setMode(status.vaultExists ? "unlock" : "create"), [status.vaultExists]);
  const select = (path: string) =>
    attempt(async () => {
      await call("vault.select", { path });
      await reloadStatus();
      setMode("unlock");
    });
  const openFile = async () => {
    const path = await pickFile("Open a vault", VAULT);
    if (path) await select(path);
  };
  const unlocking = mode === "unlock";
  return (
    <div className="lock">
      <div data-tauri-drag-region />
      <div className="panel">
        <img src="/logo.svg" alt="" />
        {wanted && (wanted.address || wanted.open || wanted.website) && (
          <p className="note">
            To connect to <strong>{wanted.address ?? wanted.open ?? "what you chose in Secret Server"}</strong>
          </p>
        )}
        {unlocking ? (
          <Unlock key={status.vaultPath} status={status} running={others ? 0 : running} />
        ) : (
          <Create path={status.vaultExists ? null : status.vaultPath} />
        )}
        {running > 0 && (others || !unlocking) && (
          <p className="note">
            {sessions(running)} of the locked vault {running === 1 ? "is" : "are"} still running, and{" "}
            {running === 1 ? "ends" : "end"} when you open another one.
          </p>
        )}
        <div className="links">
          <button type="button" className="link" onClick={goWithout}>
            Connect without a vault
          </button>
          {unlocking ? (
            <button type="button" className="link" onClick={() => setMode("create")}>
              Create another vault
            </button>
          ) : (
            status.vaultExists && (
              <button type="button" className="link" onClick={() => setMode("unlock")}>
                Back
              </button>
            )
          )}
          <button type="button" className="link" onClick={openFile}>
            Open a vault file
          </button>
          {unlocking &&
            status.recentVaults
              .filter((p) => p !== status.vaultPath)
              .slice(0, 3)
              .map((path) => (
                <button key={path} type="button" className="link" title={path} onClick={() => select(path)}>
                  {nameOf(path)}
                </button>
              ))}
        </div>
      </div>
    </div>
  );
}

function Unlock({ status, running }: { status: Status; running: number }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await work();
      await reloadStatus();
    } catch (e) {
      // Whoever closed the dialog of the system knows that.
      if (errorOf(e).code !== "cancelled") setError(errorOf(e).message);
    } finally {
      setBusy(false);
    }
  };
  const quick = status.biometricUnlock
    ? { label: `Unlock with ${status.biometry}`, method: "vault.unlockBiometry" }
    : status.deviceUnlock
      ? { label: "Unlock without the password", method: "vault.unlockDevice" }
      : null;
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        if (busy) return;
        if (password) void run(() => call("vault.unlock", { password }));
        else if (quick) void run(() => call(quick.method));
      }}
    >
      <div>
        <h1>Unlock {nameOf(status.vaultPath)}</h1>
        {running > 0 && (
          <p className="muted">
            {sessions(running)} {running === 1 ? "is" : "are"} still running.
          </p>
        )}
      </div>
      <TextField
        label="Master password"
        type="password"
        value={password}
        onChange={setPassword}
        autoFocus
        error={error}
      />
      <Button type="submit" tone="primary" large disabled={busy || !password}>
        {busy ? "Unlocking" : "Unlock"}
      </Button>
      {quick && (
        <Button large disabled={busy} onClick={() => run(() => call(quick.method))}>
          {status.biometricUnlock ? <Fingerprint size={16} /> : <LaptopMinimal size={16} />}
          {quick.label}
        </Button>
      )}
    </form>
  );
}

/** Turns what was done without a vault into one. */
export function KeepVault({ onClose }: { onClose: () => void }) {
  const status = useStore((s) => s.status);
  if (!status) return null;
  return (
    <div className="body">
      <Create path={status.vaultExists ? null : status.vaultPath} onKept={onClose} />
    </div>
  );
}

function Create({ path, onKept }: { path: string | null; onKept?: () => void }) {
  const [name, setName] = useState("My vault");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [where, setWhere] = useState<"here" | "file">(path ? "here" : "file");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const quality = strength(password);
  const submit = async () => {
    if (password !== repeat) return setError("The two passwords differ.");
    let target = path;
    if (where === "file") {
      target = await pickSave("Save the vault as", `${name}.postern`, VAULT);
      if (!target) return;
    }
    setBusy(true);
    setError("");
    try {
      await call(onKept ? "vault.keep" : "vault.create", { path: target, name, password });
      await reloadStatus();
      onKept?.();
    } catch (e) {
      setError(errorOf(e).message);
      setBusy(false);
    }
  };
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <div>
        <h1>{onKept ? "Save as a vault" : "Create your vault"}</h1>
        <p className="muted">
          Connections, passwords and keys live in one encrypted file. The master password is never stored, so nobody can
          reset it for you.
        </p>
      </div>
      <TextField label="Name" value={name} onChange={setName} />
      <TextField
        label="Master password"
        type="password"
        value={password}
        onChange={setPassword}
        autoFocus
        hint={password ? quality.text : "Four or five random words work well."}
      />
      <div className="meter" aria-hidden>
        <div style={{ width: `${quality.score * 100}%` }} />
      </div>
      <TextField label="Repeat the password" type="password" value={repeat} onChange={setRepeat} error={error} />
      {path && (
        <div className="field">
          <span className="label">Where to keep it</span>
          <Segmented
            wide
            label="Where to keep it"
            value={where}
            onChange={setWhere}
            options={[
              { value: "here", label: "On this computer" },
              { value: "file", label: "Another place" },
            ]}
          />
          <div className="hint">
            {where === "here"
              ? "In the folder of this app. You can move the file later."
              : "You choose the folder in the next step, for example one that syncs."}
          </div>
        </div>
      )}
      <Button type="submit" tone="primary" large disabled={busy || password.length < 10 || !name.trim()}>
        {busy ? "Saving" : onKept ? "Save the vault" : "Create vault"}
      </Button>
      {onKept && (
        <Button large onClick={onKept}>
          Cancel
        </Button>
      )}
    </form>
  );
}
