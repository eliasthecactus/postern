import { api, connect, connection, expect, live, login, openApp, PASSWORD, row, save, screenText, test } from "./util";

const local = (name: string) => connection(name, { protocol: "local", host: "", local: { shell: "/bin/sh" } });
const nodes = async () => (await api("vault.snapshot")).nodes as any[];

test("what was deleted comes back, at once or from the trash", async ({ page }) => {
  await save("nodes", connection("web01", { auth: login("anna", "a-secret-password") }));
  const problems = await openApp(page);
  const remove = async () => {
    await row(page, "web01").click();
    await page.keyboard.press("Delete");
    await expect(page.getByRole("dialog")).toContainText("30 days");
    await page.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(row(page, "web01")).toHaveCount(0);
  };
  await remove();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(row(page, "web01")).toBeVisible();

  await remove();
  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Trash", exact: true }).click();
  await expect(page.locator(".list-row")).toContainText("web01");
  await page.getByRole("button", { name: "Restore" }).click();
  await expect(row(page, "web01")).toBeVisible();
  await expect(page.getByText("The trash is empty.")).toBeVisible();
  const [node] = await nodes();
  expect(await api("secret.reveal", { collection: "nodes", id: node.id, path: "auth.password" })).toBe(
    "a-secret-password",
  );
  expect(problems).toEqual([]);
});

test("a backup shows what is missing and brings it back", async ({ page }) => {
  await save("nodes", connection("web01", {}));
  await openApp(page);
  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Vault file" }).click();
  // The first change after an hour makes a backup, and a restore makes one in any case.
  const [first] = await api("backup.list");
  await page.getByRole("button", { name: "Look inside" }).first().click();
  await expect(page.locator(".backups")).toContainText(/connections/);
  await page.getByRole("button", { name: "Go back to it…" }).click();
  await expect(page.getByRole("dialog")).toContainText("The state of now is kept as a backup first.");
  await page.getByRole("button", { name: "Go back", exact: true }).click();
  await expect(row(page, "web01")).toHaveCount(0);
  expect((await api("backup.list")).length).toBeGreaterThan(first ? 1 : 0);

  await page.getByRole("button", { name: "Look inside" }).first().click();
  await expect(page.locator(".backups")).toContainText("Not in the vault any more: web01.");
  await page.getByRole("button", { name: "Bring back what is missing" }).click();
  await expect(row(page, "web01")).toBeVisible();
});

test("several entries are changed together", async ({ page }) => {
  const folder = await save("nodes", { kind: "folder", name: "Bern", order: 0 });
  await save("nodes", connection("web01", { order: 1, tags: ["old", "linux"], auth: login("anna", "first-password") }));
  await save("nodes", connection("web02", { order: 2, port: 2222, auth: login("ben", "second-password") }));
  await openApp(page);
  await row(page, "web01").click();
  await row(page, "web02").click({ modifiers: ["ControlOrMeta"] });
  await row(page, "web02").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit together…" }).click();
  const dialog = page.getByRole("dialog");
  const change = dialog.getByRole("button", { name: "Change 2 entries" });
  await expect(change).toBeDisabled();
  await dialog.getByRole("checkbox", { name: "Folder" }).check();
  await dialog.getByLabel("Move to").selectOption({ label: "Bern" });
  await dialog.getByRole("checkbox", { name: "Add tags" }).check();
  await dialog.getByLabel("Tags to add").fill("prod, linux");
  await dialog.getByRole("checkbox", { name: "Remove tags" }).check();
  await dialog.getByLabel("Tags to remove").fill("Old");
  await page.screenshot({ path: "target/shots/bulk.png" });
  await change.click();
  await expect(dialog).toHaveCount(0);
  const found = Object.fromEntries((await nodes()).map((n) => [n.name, n]));
  expect([found.web01.parent, found.web02.parent]).toEqual([folder, folder]);
  expect(found.web01.tags).toEqual(["linux", "prod"]);
  expect(found.web02.tags).toEqual(["prod", "linux"]);
  // What was not switched on stays: ports, users and passwords.
  expect([found.web02.port, found.web01.auth.username]).toEqual([2222, "anna"]);
  expect(await api("secret.reveal", { collection: "nodes", id: found.web02.id, path: "auth.password" })).toBe(
    "second-password",
  );
});

test("connections are copied and pasted, and so are addresses", async ({ page }) => {
  await save("nodes", { kind: "folder", name: "Bern", order: 0 });
  await save("nodes", connection("web01", { order: 1, auth: login("anna", "a-secret-password") }));
  await openApp(page);
  await row(page, "web01").click();
  await page.keyboard.press("ControlOrMeta+c");
  await expect(page.getByText("web01 copied.")).toBeVisible();
  expect(await api("clipboard.read")).toBe("127.0.0.1");
  await row(page, "Bern").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Paste" }).click();
  await expect.poll(async () => (await nodes()).filter((n) => n.name === "web01" && n.parent).length).toBe(1);

  await api("clipboard.write", { text: "root@10.0.0.7:2222\nrdp://10.0.0.8\n" });
  await row(page, "Bern").click();
  await page.getByRole("tree").press("ControlOrMeta+v");
  await expect(page.getByText("2 connections added.")).toBeVisible();
  const added = (await nodes()).filter((n) => n.host.startsWith("10.0.0."));
  expect(added.map((n) => [n.protocol, n.port])).toEqual([
    ["ssh", 2222],
    ["rdp", null],
  ]);
});

test("a workspace opens its tabs again, and so does the next start", async ({ page }) => {
  for (const name of ["one", "two"]) await save("nodes", local(name));
  await openApp(page);
  await connect(page, "one");
  await connect(page, "two");
  await page.getByRole("button", { name: "Start page" }).click();
  await page.getByRole("button", { name: "Save the open tabs as a workspace…" }).click();
  await page.getByLabel("Name", { exact: true }).fill("Morning");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  const door = page.getByRole("button", { name: /^Morning/ });
  await expect(door).toContainText("one, two");
  await expect.poll(async () => (await api("tabs.load"))?.length).toBe(2);

  // A window that starts afresh offers the tabs of the last one.
  await page.reload();
  await expect(page.getByText("2 tabs were open last time: one, two")).toBeVisible();
  await page.getByRole("button", { name: "Open them again" }).click();
  await expect(page.getByRole("tab")).toHaveCount(2);
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();

  await page.reload();
  await page.getByRole("button", { name: "Not needed" }).click();
  await door.click();
  await expect(page.getByRole("tab")).toHaveCount(2);
  await live(page);
});

test("a session that ends behind the lock connects again after it", async ({ page }) => {
  await save("nodes", local("shell"));
  await openApp(page);
  await connect(page, "shell");
  await api("vault.lock");
  await page.evaluate(() => {
    const { getStore, setStore } = (window as any).postern;
    const { views } = getStore();
    // As when a network drops: the first attempt to connect again meets the lock.
    const [view] = Object.values(views) as any[];
    setStore({ views: { ...views, [view.id]: { ...view, state: "failed", code: "locked", session: null } } });
  });
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.keyboard.press("Enter");
  await live(page);
  await page.keyboard.type("echo back-$((40+2))\n");
  await expect.poll(() => screenText(page)).toContain("back-42");
});

test("a recording is found by its text and played again", async ({ page }) => {
  await save("nodes", { ...local("shell"), terminal: { logSession: true } });
  await openApp(page);
  await connect(page, "shell");
  await expect(page.locator(".statusbar .recording")).toBeVisible();
  await page.keyboard.type("echo needle-$((40+2))\n");
  await expect.poll(() => screenText(page)).toContain("needle-42");
  await page.keyboard.type("exit\n");
  await expect(page.getByText("The shell ended")).toHaveCount(0);
  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Recordings" }).click();
  await page.getByLabel("Search in all recordings").fill("needle-42");
  await page.keyboard.press("Enter");
  await page.locator(".hits-list .list-row").first().click();
  const player = page.getByRole("dialog");
  await expect(player.locator(".xterm-rows")).toContainText("needle-42");
  await page.screenshot({ path: "target/shots/player.png" });
  await player.getByRole("button", { name: "Close" }).click();
  await page.getByLabel("Search in all recordings").fill("");
  await page.getByRole("button", { name: "Delete the recording of shell" }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("No recordings yet.")).toBeVisible();
});

test("a snippet asks for what it needs before it is typed", async ({ page }) => {
  await save("nodes", local("shell"));
  await save("snippets", { name: "Say", body: "echo '{name}' got {ask:Word}", sendEnter: true });
  await openApp(page);
  await connect(page, "shell");
  await page.getByRole("button", { name: "Snippets" }).last().click();
  await page.getByRole("menuitem", { name: "Say" }).click();
  await page.getByRole("dialog").getByLabel("Word").fill("mail");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect.poll(() => screenText(page)).toContain("shell got mail");
});
