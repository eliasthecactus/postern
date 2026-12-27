import { randomUUID } from "node:crypto";
import { defineConfig } from "@playwright/test";

// The real UI and the real engine, joined by the development bridge. Sessions need `scripts/testbed.sh`.
const port = 14310;
const vite = 14320;
// The bridge can run commands, so only this run knows how to talk to it. The workers inherit the variable.
process.env.POSTERN_TOKEN ??= randomUUID();
const token = process.env.POSTERN_TOKEN;

export default defineConfig({
  testDir: "tests/e2e",
  outputDir: "test-results",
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
      env: { POSTERN_DIR: "target/e2e", POSTERN_PORT: String(port), POSTERN_TOKEN: token },
      port,
      timeout: 600_000,
    },
    {
      command: "npx vite",
      env: { VITE_PORT: String(vite), POSTERN_PORT: String(port), POSTERN_TOKEN: token },
      port: vite,
    },
  ],
});
