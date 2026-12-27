import { writeFileSync } from "node:fs";
import { api, connection, expect, login, openApp, row, save, test } from "./util";

test("folders pass their login on to what is inside", async ({ page }) => {
  const problems = await openApp(page);
  await page.getByRole("button", { name: "New folder" }).click();
  await page.getByLabel("Name", { exact: true }).fill("Bern");
  await page.getByRole("button", { name: "Login", exact: true }).click();
  await page.getByLabel("Login", { exact: true }).selectOption({ label: "Only for this entry" });
  await page.getByLabel("User name").fill("ops");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(row(page, "Bern")).toBeVisible();

  await row(page, "Bern").click();
  await page.getByRole("button", { name: "New connection" }).first().click();
  await page.getByLabel("Name", { exact: true }).fill("web01");
  await page.getByLabel("Host", { exact: true }).fill("10.0.0.5");
  await page.getByRole("button", { name: "Login", exact: true }).click();
  await expect(page.getByLabel("Login", { exact: true })).toHaveValue("inherit");
  await expect(page.getByLabel("Login", { exact: true }).locator("option:checked")).toHaveText("Same as Bern");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(row(page, "web01")).toContainText("10.0.0.5");

  await page.getByLabel("Filter connections").fill("10.0.0");
  await expect(row(page, "web01")).toBeVisible();
  await page.getByLabel("Filter connections").fill("nothing like this");
  await expect(row(page, "web01")).toHaveCount(0);
  await page.getByRole("button", { name: "Clear the filter" }).click();

  await row(page, "Bern").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await expect(page.getByRole("dialog")).toContainText("Everything inside goes too.");
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(row(page, "web01")).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("a connection is dragged into a folder", async ({ page }) => {
  const folder = await save("nodes", { kind: "folder", name: "Target", order: 1 });
  await save("nodes", connection("mover", { order: 2 }));
  await openApp(page);
  const from = (await row(page, "mover").boundingBox())!;
  const to = (await row(page, "Target").boundingBox())!;
  await page.mouse.move(from.x + 60, from.y + 12);
  await page.mouse.down();
  await page.mouse.move(to.x + 70, to.y + to.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect
    .poll(async () => (await api("vault.snapshot")).nodes.find((n: any) => n.name === "mover").parent)
    .toBe(folder);
});

test("the palette finds connections and connects to typed addresses", async ({ page }) => {
  await save("nodes", connection("core-switch", { host: "10.1.1.1" }));
  await openApp(page);
  await page.getByRole("button", { name: /^Connect \(/ }).click();
  await page.keyboard.type("core");
  await expect(page.getByRole("option").first()).toContainText("core-switch");
  await page.getByRole("combobox").fill("admin@10.9.9.9:2222");
  await expect(page.getByRole("option").first()).toContainText("Connect to");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("combobox")).toHaveCount(0);
});

test("an mRemoteNG file is previewed and imported", async ({ page }) => {
  const path = `${process.cwd()}/target/e2e/confCons.xml`;
  writeFileSync(
    path,
    `<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" Export="false" EncryptionEngine="AES" BlockCipherMode="GCM" KdfIterations="1000" FullFileEncryption="false" Protected="" ConfVersion="2.6">
  <Node Name="Zurich" Type="Container" Expanded="true" Username="" Domain="" Password="">
    <Node Name="dc01" Type="Connection" Hostname="dc01.example.com" Protocol="RDP" Port="3389" Username="admin" Domain="EXAMPLE" Password="" />
    <Node Name="edge" Type="Connection" Hostname="edge.example.com" Protocol="SSH2" Port="22" Username="root" Domain="" Password="" />
  </Node>
</mrng:Connections>`,
  );
  await openApp(page);
  await page.getByRole("button", { name: "Import from another tool" }).click();
  await page.getByRole("button", { name: "Choose a file" }).click();
  await page.getByLabel("Path").fill(path);
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByRole("heading", { name: /2 connections in 1 folders?/ })).toBeVisible();
  await page.getByRole("button", { name: "Import", exact: true }).click();
  await expect(row(page, "dc01")).toBeVisible();
  await expect(row(page, "edge")).toBeVisible();
});

test("every settings page opens", async ({ page }) => {
  await save("credentials", {
    name: "Domain admin",
    source: { type: "login", username: "admin", password: { $secret: "x" } },
  });
  await save("snippets", { name: "Disk use", body: "df -h", sendEnter: true });
  await save("nodes", connection("web01", { auth: login() }));
  const problems = await openApp(page);
  await page.getByRole("button", { name: /^Settings/ }).click();
  const pages = page.getByRole("navigation", { name: "Settings" }).getByRole("button");
  const names = await pages.allTextContents();
  expect(names.length).toBeGreaterThan(10);
  for (const name of names) {
    await pages.filter({ hasText: name }).first().click();
    await expect(page.locator(".sheet h1")).toBeVisible();
    await page.screenshot({ path: `target/shots/settings-${name.toLowerCase().replaceAll(" ", "-")}.png` });
  }
  expect(problems).toEqual([]);
});
