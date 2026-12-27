import { type ChildProcess, spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { api, PASSWORD, PORT } from "./util";

// Ben has an engine of his own. The page belongs to the other person.
const BEN = `http://127.0.0.1:${PORT + 1}`;
export const ben = <T = any>(method: string, params: object = {}) => api<T>(method, params, BEN);
const started: ChildProcess[] = [];

function run(program: string, args: string[], env: object, ready: RegExp): Promise<string> {
  const child = spawn(`target/debug/${program}`, args, { env: { ...process.env, ...env } });
  started.push(child);
  return new Promise((resolve, reject) => {
    let text = "";
    child.stdout.on("data", (data) => {
      text += data;
      if (ready.test(text)) resolve(text);
    });
    child.stderr.on("data", (data) => {
      text += data;
    });
    child.on("exit", () => reject(new Error(`${program} ended: ${text}`)));
  });
}

/** Starts a server for shared vaults and returns its key. */
export async function server(port: number, ...more: string[]): Promise<string> {
  const data = mkdtempSync("target/e2e/server-");
  const args = ["--data", data, "--listen", `127.0.0.1:${port}`, ...more];
  const text = await run("postern-server", args, {}, /Certificate|Without TLS/);
  return /vaults: (\S+)/.exec(text)?.[1] ?? "";
}

export const startBen = () =>
  run(
    "postern-devbridge",
    [],
    { POSTERN_DIR: mkdtempSync("target/e2e/ben-"), POSTERN_PORT: String(PORT + 1) },
    /bridge on/,
  );

export async function emptyBen() {
  await ben("vault.lock");
  const path = `${process.cwd()}/target/e2e/ben-${PORT}-${Date.now()}.postern`;
  await ben("vault.create", { path, name: "Ben", password: PASSWORD });
}

export function stopAll() {
  for (const child of started.splice(0)) child.kill();
}
