import { Fingerprint } from "lucide-react";
import { useEffect, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { pickFile, pickSave } from "../lib/platform";
import { attempt, reloadStatus, useStore } from "../lib/store";
import type { Status } from "../lib/types";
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

export function LockScreen({ status }: { status: Status }) {
  const running = useStore((s) => Object.values(s.views).filter((v) => v.state === "connected").length);
  const [mode, setMode] = useState<"unlock" | "create">(status.vaultExists ? "unlock" : "create");
  useEffect(() => setMode(status.vaultExists ? "unlock" : "create"), [status.vaultExists]);
  const openFile = async () => {
    const path = await pickFile("Open a vault", VAULT);
    if (path)
      await attempt(async () => {
        await call("vault.select", { path });
        await reloadStatus();
        setMode("unlock");
      });
  };
  const name = status.vaultPath
    .split(/[\\/]/)
    .pop()
    ?.replace(/\.postern$/, "");
  return (
    <div className="lock">
      <div data-tauri-drag-region />
      <div className="panel">
        <img src="/logo.svg" alt="" />
        {mode === "unlock" ? (
          <Unlock key={status.vaultPath} device={status.deviceUnlock} name={name ?? ""} running={running} />
        ) : (
          <Create path={status.vaultExists ? null : status.vaultPath} />
        )}
        <div className="links">
          {mode === "unlock" ? (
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
          {mode === "unlock" &&
            status.recentVaults
              .filter((p) => p !== status.vaultPath)
              .slice(0, 3)
              .map((path) => (
                <button
                  key={path}
                  type="button"
                  className="link"
                  title={path}
                  onClick={() =>
                    attempt(async () => {
                      await call("vault.select", { path });
                      await reloadStatus();
                    })
                  }
                >
                  {path
                    .split(/[\\/]/)
                    .pop()
                    ?.replace(/\.postern$/, "")}
                </button>
              ))}
        </div>
      </div>
    </div>
  );
}

function Unlock({ device, name, running }: { device: boolean; name: string; running: number }) {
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
      setError(errorOf(e).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        if (password) void run(() => call("vault.unlock", { password }));
      }}
    >
      <div>
        <h1>Unlock {name}</h1>
        {running > 0 && (
          <p className="muted">{running === 1 ? "One session is" : `${running} sessions are`} still running.</p>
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
      {device && (
        <Button large disabled={busy} onClick={() => run(() => call("vault.unlockDevice"))}>
          <Fingerprint size={16} />
          Unlock with this device
        </Button>
      )}
    </form>
  );
}

function Create({ path }: { path: string | null }) {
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
      await call("vault.create", { path: target, name, password });
      await reloadStatus();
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
        <h1>Create your vault</h1>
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
        <Segmented
          label="Where to keep the vault"
          value={where}
          onChange={setWhere}
          options={[
            { value: "here", label: "Keep it on this computer" },
            { value: "file", label: "Choose a place" },
          ]}
        />
      )}
      <Button type="submit" tone="primary" large disabled={busy || password.length < 10 || !name.trim()}>
        {busy ? "Creating" : "Create vault"}
      </Button>
    </form>
  );
}
