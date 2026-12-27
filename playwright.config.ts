import { randomUUID } from "node:crypto";
import { defineConfig } from "@playwright/test";

// The real UI and the real engine, joined by the development bridge. Sessions need `scripts/testbed.sh`.
// Runs with a different POSTERN_GROUP (0 to 9) and different files can go side by side.
const group = Number(process.env.POSTERN_GROUP ?? 0);
const port = 14310 + group * 1000;
const vite = port + 10;
const dir = group ? `target/e2e/group-${group}` : "target/e2e";
// The bridge can run commands, so only this run knows how to talk to it. The workers inherit the variable.
process.env.POSTERN_TOKEN ??= randomUUID();
const token = process.env.POSTERN_TOKEN;

export default defineConfig({
  testDir: "tests/e2e",
  outputDir: group ? `test-results/group-${group}` : "test-results",
  timeout: 40_000,
  expect: { timeout: 12_000 },
  // Every test shares one engine, and an engine has one vault.
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL: `http://127.0.0.1:${vite}`,
    viewport: { width: 1280, height: 800 },
    colorScheme: "dark",
    trace: "retain-on-failure",
  },
  webServer: [
    {
      command: "cargo build -q -p postern-server && cargo run -q -p postern-devbridge",
      env: { POSTERN_DIR: dir, POSTERN_PORT: String(port), POSTERN_TOKEN: token },
      port,
      timeout: 600_000,
    },
    {
      // Vite wants to be alone in a project because of its cache. A group brings its own.
      command: group ? "npx vite --bypass-lock" : "npx vite",
      env: {
        VITE_PORT: String(vite),
        VITE_CACHE: group ? `${dir}/vite` : "",
        POSTERN_PORT: String(port),
        POSTERN_TOKEN: token,
      },
      port: vite,
    },
  ],
});
