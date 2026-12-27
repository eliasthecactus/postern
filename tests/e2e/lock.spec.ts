import { existsSync } from "node:fs";
import type { Page } from "@playwright/test";
import { api, connect, connection, expect, live, openApp, PASSWORD, row, save, screenText, test } from "./util";

const local = (name: string) => connection(name, { protocol: "local", host: "", local: { shell: "/bin/sh" } });
const path = (name: string) => `${process.cwd()}/target/e2e/${name}-${Date.now()}.postern`;

async function fillVault(page: Page, name: string, button: string) {
  await page.getByLabel("Name", { exact: true }).fill(name);
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.getByLabel("Repeat the password").fill(PASSWORD);
  await page.getByRole("button", { name: button }).click();
}

test("another vault does not lead to the sessions of a locked one", async ({ page }) => {
  await save("nodes", local("shell"));
  await openApp(page);
  await connect(page, "shell");
  await page.keyboard.type("echo private-$((40+2))\n");
  await expect.poll(() => screenText(page)).toContain("private-42");

  // Anyone at the lock screen can make a vault with a password of their own.
  await api("vault.lock");
  await expect(page.getByText("One session is still running.")).toBeVisible();
  await page.getByRole("button", { name: "Create another vault" }).click();
  await expect(page.getByText("ends when you open another one")).toBeVisible();
  await fillVault(page, "Intruder", "Create vault");
  await page.getByLabel("Path").fill(path("intruder"));
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByText("Your vault is empty")).toBeVisible();
  await expect(page.locator(".pane")).toHaveCount(0);
  await expect(page.getByRole("tab")).toHaveCount(0);
});

test("the same vault leads back to its sessions", async ({ page }) => {
  await save("nodes", local("shell"));
  await openApp(page);
  await connect(page, "shell");
  await page.keyboard.type("echo private-$((40+2))\n");
  await expect.poll(() => screenText(page)).toContain("private-42");
  await api("vault.lock");
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.keyboard.press("Enter");
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  expect(await screenText(page)).toContain("private-42");
});

test("everything works without a vault, and can become one", async ({ page }) => {
  await openApp(page);
  await api("vault.lock");
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
  await save("nodes", local("shell"));
  await connect(page, "shell");
  await page.keyboard.type("echo loose-$((40+2))\n");
  await expect.poll(() => screenText(page)).toContain("loose-42");

  // Saving it keeps the session.
  await page.getByRole("button", { name: "Save…" }).click();
  await fillVault(page, "Kept", "Save the vault");
  const file = path("kept");
  await page.getByLabel("Path").fill(file);
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByText("Nothing here is saved.")).toHaveCount(0);
  await expect(row(page, "shell")).toBeVisible();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  expect(existsSync(file)).toBe(true);
  expect((await api("app.status")).temporary).toBe(false);
});

test("leaving without a vault ends everything, after a question", async ({ page }) => {
  await openApp(page);
  await api("vault.lock");
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await save("nodes", local("shell"));
  await connect(page, "shell");
  await page.getByRole("button", { name: /^Leave/ }).click();
  await page.getByRole("button", { name: "Close", exact: true }).click();
  await expect(page.getByLabel("Master password")).toBeVisible();
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
  await expect(page.getByRole("tab")).toHaveCount(0);
  await expect(row(page, "shell")).toHaveCount(0);
});

test("sessions behind the lock end only after a question", async ({ page }) => {
  await save("nodes", local("shell"));
  await openApp(page);
  await connect(page, "shell");
  await api("vault.lock");
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByLabel("Master password")).toBeVisible();
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await page.getByRole("button", { name: "End and go on" }).click();
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
  await expect(page.getByRole("tab")).toHaveCount(0);
});

const invoke = (...args: string[]) => api("dev.invoke", { args });

test("the command line opens saved connections, after unlocking", async ({ page }) => {
  const id = await save("nodes", { kind: "folder", name: "Production" });
  await save("nodes", { ...local("shell"), parent: id });
  await save("nodes", local("shell"));
  await openApp(page);
  await invoke("--open", "production/shell");
  await live(page);
  await expect(page.getByRole("tab")).toHaveCount(1);

  await invoke("--open", "nowhere");
  await expect(page.getByText("There is no connection called nowhere.")).toBeVisible();

  await api("vault.lock");
  await invoke("--open", "Production/shell");
  await expect(page.getByText("To connect to Production/shell")).toBeVisible();
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("tab")).toHaveCount(2);
});

test("a password on the command line is not shown at the lock", async ({ page }) => {
  await openApp(page);
  await api("vault.lock");
  await invoke("ssh://alice:hunter2@web01.example.com");
  await expect(page.getByText("To connect to ssh://alice@web01.example.com")).toBeVisible();
  await expect(page.locator("body")).not.toContainText("hunter2");
});

test("a login alone is enough for a question before leaving", async ({ page }) => {
  await openApp(page);
  await api("vault.lock");
  await page.getByRole("button", { name: "Connect without a vault" }).click();
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
  await save("credentials", { name: "Key", login: { username: "alice" } });
  await page.getByRole("button", { name: /^Leave/ }).click();
  await expect(page.getByRole("dialog")).toContainText("Close without saving?");
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
});

test("the command line connects without a vault, but never at the cost of a session", async ({ page }) => {
  await save("nodes", local("shell"));
  await openApp(page);
  await api("vault.lock");
  // Nobody listens there, so the attempt itself is what counts.
  await invoke("--no-vault", "telnet://127.0.0.1:9");
  await expect(page.getByText("Nothing here is saved.")).toBeVisible();
  await expect(page.getByRole("heading", { name: /No connection to/ })).toBeVisible();

  await api("item.save", { collection: "nodes", item: local("shell") });
  await connect(page, "shell");
  const vault = (await api("app.status")).vaultPath;
  await invoke("--vault", "/somewhere/else.postern");
  await expect(page.getByText("Another vault is open.")).toBeVisible();
  expect((await api("app.status")).vaultPath).toBe(vault);
});
