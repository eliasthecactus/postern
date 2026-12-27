// Starts the real desktop app with an empty data folder, lets drive.js use it, and checks the result.
// Usage: node tests/smoke/run.mjs <binary> [seconds to stay open afterwards]
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

const [binary, linger = "0"] = process.argv.slice(2);
const dir = mkdtempSync(join(tmpdir(), "postern-smoke-"));
const logDir = join(dir, "logs");
mkdirSync(logDir);
const windows = process.platform === "win32";
const facts = { logDir, shell: windows ? "cmd.exe" : "/bin/sh", testbed: !!process.env.POSTERN_TESTBED };
const script = `window.SMOKE = ${JSON.stringify(facts)};\n${readFileSync(join(import.meta.dirname, "drive.js"), "utf8")}`;

const app = spawn(resolve(binary), {
  env: { ...process.env, POSTERN_DIR: dir, POSTERN_SCRIPT: script, RUST_LOG: "warn" },
  stdio: ["ignore", "inherit", "inherit"],
});
let ended = null;
app.on("exit", (code, signal) => {
  ended = signal ?? code;
});

const settings = join(dir, "settings.json");
const saved = () => (existsSync(settings) ? JSON.parse(readFileSync(settings, "utf8")).ui : undefined);
const report = () => saved()?.report;
let second = null;
for (const start = Date.now(); !report() && ended === null && Date.now() - start < 120_000; await wait(250)) {
  if (second || !saved()?.ready) continue;
  // Nobody listens on this port. The tab is what counts.
  second = spawnSync(resolve(binary), ["telnet://127.0.0.1:9"], { env: { ...process.env, POSTERN_DIR: dir }, timeout: 30_000 });
}
const lines = report() ?? [`problem: no report${ended === null ? "" : `, the app ended with ${ended}`}`];
await wait(Number(linger) * 1000);
const recorded = readdirSync(logDir).map((name) => readFileSync(join(logDir, name), "utf8")).join("");
// Once as typed, once as printed by the shell.
const echoes = recorded.split("smoke-test").length - 1;
lines.push(`${second?.status === 0 ? "ok" : "problem"}: the second start hands over and ends (${second?.status})`);
for (const [arg, code, text] of [["--version", 0, /^Postern \d/], ["--help", 0, /Usage/], ["--nonsense", 2, /no option/]]) {
  const { status, stdout, stderr } = spawnSync(resolve(binary), [arg], { encoding: "utf8", timeout: 30_000 });
  const right = status === code && text.test(stdout + stderr);
  lines.push(`${right ? "ok" : "problem"}: ${arg} ends with ${status}`);
}
lines.push(`${echoes >= 2 ? "ok" : "problem"}: the shell printed the text (${echoes} times in the log)`);
app.kill();
await wait(500);
try {
  rmSync(dir, { recursive: true, force: true });
} catch {
  // Windows may still hold a file. The folder is in the temporary directory anyway.
}
console.log(lines.join("\n"));
process.exit(lines.includes("done") && !lines.some((l) => l.startsWith("problem")) ? 0 : 1);
