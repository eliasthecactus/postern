// The interface in a normal browser, with the real engine behind it. For development only.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";

const env = { ...process.env, POSTERN_TOKEN: randomUUID() };
const start = (command, ...args) =>
  spawn(command, args, { env, stdio: "inherit", shell: process.platform === "win32" }).on("exit", (code) => stop(code));
const running = [start("cargo", "run", "-p", "postern-devbridge"), start("npx", "vite")];

function stop(code) {
  for (const child of running) child.kill();
  process.exit(code ?? 0);
}
process.on("SIGINT", () => stop(0));
