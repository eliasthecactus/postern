import { type ChildProcess, spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { api, connection, expect, login, openApp, PASSWORD, row, save, test } from "./util";

// Ben has an engine of his own. The page belongs to the other person.
const BEN = "http://127.0.0.1:14311";
const ben = <T = any>(method: string, params: object = {}) => api<T>(method, params, BEN);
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

async function server(port: number, ...more: string[]): Promise<string> {
  const data = mkdtempSync("target/e2e/server-");
  const args = ["--data", data, "--listen", `127.0.0.1:${port}`, ...more];
  const text = await run("postern-server", args, {}, /Certificate|Without TLS/);
  return /vaults: (\S+)/.exec(text)?.[1] ?? "";
}

test.beforeAll(async () => {
  const env = { POSTERN_DIR: mkdtempSync("target/e2e/ben-"), POSTERN_PORT: "14311" };
  await run("postern-devbridge", [], env, /bridge on/);
});
test.beforeEach(async () => {
  await ben("vault.lock");
  const path = `${process.cwd()}/target/e2e/ben-${Date.now()}.postern`;
  await ben("vault.create", { path, name: "Ben", password: PASSWORD });
});
test.afterAll(() => {
  for (const child of started) child.kill();
});

const names = async () => (await ben("vault.snapshot")).nodes.map((n: { name: string }) => n.name).sort();

test("shares a folder, invites people and lets them in", async ({ page }) => {
  const key = await server(14343);
  const folder = await save("nodes", { kind: "folder", name: "Servers", notes: "All of them" });
  await save("nodes", connection("web01", { parent: folder, auth: login() }));
  const problems = await openApp(page);

  await row(page, "Servers").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Share this folder" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Your name").fill("Olga");
  await dialog.getByLabel("Address of the server").fill("127.0.0.1:14343");
  await dialog.getByLabel("Key of the server").fill("WRONG");
  await dialog.getByRole("button", { name: "Share", exact: true }).click();
  await page.getByRole("button", { name: "Trust and connect" }).click();
  await expect(dialog.getByRole("alert")).toContainText("not the key of the server");
  await dialog.getByLabel("Key of the server").fill(key);
  await dialog.getByRole("button", { name: "Share", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Shared vaults" })).toBeVisible();
  await expect(page.getByText("Up to date")).toBeVisible();
  await expect(row(page, "Servers")).toHaveCount(1);
  await expect(row(page, "web01")).toBeVisible();

  // The invite alone is enough.
  await page.getByRole("button", { name: "Invite", exact: true }).click();
  await dialog.getByLabel("Role").selectOption("editor");
  await dialog.getByRole("button", { name: "The invite is enough" }).click();
  await dialog.getByRole("button", { name: "Create the invite" }).click();
  const code = (await dialog.locator("pre").textContent()) ?? "";
  await dialog.getByRole("button", { name: "Close" }).click();
  await ben("share.join", { code, me: "Ben" });
  await expect(page.getByLabel("Role of Ben")).toHaveValue("editor");
  await expect.poll(names).toEqual(["Servers", "web01"]);
  const shared = (await ben("vault.snapshot")).nodes.find((n: { name: string }) => n.name === "web01");
  expect(shared.auth, "the login was not shared").toEqual({ mode: "prompt", username: "" });

  // What Ben does shows up here.
  await ben("item.save", { collection: "nodes", item: connection("db01", { parent: shared.parent }) });
  await expect(row(page, "db01")).toBeVisible();
  await ben("item.delete", { collection: "nodes", ids: [shared.id] });
  await expect(row(page, "web01")).toHaveCount(0);

  await page.getByRole("button", { name: "Remove Ben" }).click();
  await dialog.getByRole("button", { name: "Remove" }).click();
  await expect(page.getByLabel("Role of Ben")).toHaveCount(0);
  await expect.poll(names).toEqual([]);

  // This time someone looks at who comes in.
  await page.getByRole("button", { name: "Invite", exact: true }).click();
  await dialog.getByRole("button", { name: "Create the invite" }).click();
  const second = (await dialog.locator("pre").textContent()) ?? "";
  await dialog.getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: "Close settings" }).click();
  const joined = await ben("share.join", { code: second, me: "Ben" });
  expect(joined.waiting).toBe(true);
  await expect(page.getByText("Ben would like to join Servers.")).toBeVisible();
  await page.getByTitle("Would like to join").click();
  await expect(page.getByText(joined.code).first()).toBeVisible();
  await page.getByRole("button", { name: "Let in" }).click();
  await expect(page.getByLabel("Role of Ben")).toHaveValue("viewer");
  await expect.poll(names).toEqual(["Servers", "db01"]);
  await page.getByRole("button", { name: "Activity" }).click();
  await expect(page.getByText("Olga let Ben in (can use)")).toBeVisible();
  // The browser reports the refused key as well.
  expect(problems.filter((p) => !p.includes("Failed to load resource"))).toEqual([]);
});

test("joins with an invite and may use, but not change", async ({ page }) => {
  const key = await server(14344, "--plain");
  const params = { server: "http://127.0.0.1:14344", key, name: "Operations", me: "Ben" };
  const id = await ben<string>("share.create", params);
  await ben("item.save", { collection: "nodes", item: connection("web01", { parent: id, auth: login() }) });
  const code = await ben<string>("share.invite", { id, role: "viewer", approval: false, uses: 1, days: 1 });
  await openApp(page);

  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Shared vaults" }).click();
  await page.getByRole("button", { name: "Join with an invite" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Invite").fill("not a code");
  await dialog.getByLabel("Your name").fill("Cleo");
  await dialog.getByRole("button", { name: "Join" }).click();
  await expect(dialog.getByRole("alert")).toContainText("not an invite code");
  await dialog.getByLabel("Invite").fill(code);
  await dialog.getByRole("button", { name: "Join" }).click();
  await expect(page.getByText("You are in Operations now.")).toBeVisible();
  await expect(row(page, "web01")).toBeVisible();
  await expect(page.getByLabel("Role of")).toHaveCount(0);

  await row(page, "web01").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Copy password" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Delete" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Edit" }).click();
  await expect(dialog.getByLabel("Host")).toBeDisabled();
  await expect(dialog.getByText(/Last changed by Ben/)).toBeVisible();
  await dialog.getByRole("button", { name: "Login", exact: true }).click();
  await dialog.getByRole("button", { name: "Only mine" }).click();
  await dialog.getByLabel("User name").fill("cleo");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  const nodes = (await api("vault.snapshot")).nodes;
  expect(nodes.find((n: { name: string }) => n.name === "web01").ownAuth.username).toBe("cleo");
  const seen = (await ben("vault.snapshot")).nodes.find((n: { name: string }) => n.name === "web01");
  expect(seen.ownAuth).toBeNull();

  const { shares } = await ben("vault.snapshot");
  const members = Object.entries<{ name: string }>(shares[0].roster.members);
  await ben("share.remove", { id, person: members.find(([, m]) => m.name === "Cleo")?.[0] });
  await expect(page.getByText("Operations is no longer shared with you")).toBeVisible();
  await expect(row(page, "web01")).toHaveCount(0);
});
