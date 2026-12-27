import type { Page } from "@playwright/test";
import { api, expect, litPixels, login, openApp, row, save, screenText, test, testbed } from "./util";

test.skip(!testbed, "needs scripts/testbed.sh and POSTERN_TESTBED=1");

const platform = (kind: string, url: string, username: string) => ({
  name: kind,
  kind: "folder",
  platform: { kind, url, auth: login(username, "demo-pass"), autoRefresh: false },
});

const refresh = async (page: Page, name: string) => {
  await page.getByRole("button", { name: `Refresh ${name}` }).click();
};
const pick = async (page: Page, name: string, item: string) => {
  await row(page, name).click({ button: "right" });
  await page.getByRole("menuitem", { name: item }).click();
};

test("a Guacamole server is added by hand and its connections open", async ({ page }) => {
  const problems = await openApp(page);
  await page.getByRole("button", { name: "Add Guacamole, Proxmox or vCenter" }).click();
  await page.getByRole("menuitem", { name: "Guacamole…" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Enter the address");
  await page.getByLabel("Address of Guacamole").fill("http://127.0.0.1:8088/guacamole");
  await page.getByRole("button", { name: "Sign-in" }).click();
  await page.getByLabel("User name").fill("demo");
  await page.getByLabel("Password", { exact: true }).fill("demo-pass");
  await page.getByRole("button", { name: "Save", exact: true }).click();

  await expect(row(page, "nowhere")).toBeVisible();
  await row(page, "shell").dblclick();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  const screen = page.getByRole("application", { name: "Screen of shell" });
  await expect.poll(() => litPixels(page)).toBeGreaterThan(50);
  await screen.click();
  await page.keyboard.type("exit\n");
  await expect(page.getByRole("heading", { name: "Disconnected" })).toBeVisible();

  await row(page, "screen").dblclick();
  await expect.poll(() => litPixels(page)).toBeGreaterThan(1000);
  await row(page, "nowhere").dblclick();
  await expect(page.locator(".card .message")).toContainText("could not reach the server");
  expect(problems).toEqual([]);
});

test("Proxmox machines show their state, their consoles and their switches", async ({ page }) => {
  await save("nodes", platform("proxmox", "127.0.0.1", "root"));
  const problems = await openApp(page);
  await refresh(page, "proxmox");
  await page.getByRole("button", { name: "Trust and connect" }).click();
  await expect(row(page, "web").locator(".power-on")).toBeVisible();
  await expect(row(page, "spare").locator(".power-off")).toBeVisible();

  await row(page, "db").dblclick();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  await page.keyboard.type("echo $((20+22))-ok\n");
  await expect.poll(() => screenText(page)).toContain("42-ok");
  await row(page, "web").dblclick();
  await expect.poll(() => litPixels(page)).toBeGreaterThan(1000);

  await pick(page, "spare", "Start");
  await expect(row(page, "spare").locator(".power-on")).toBeVisible();
  await pick(page, "spare", "Stop at once…");
  await expect(page.getByRole("dialog")).toContainText("pulling the plug");
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(row(page, "spare").locator(".power-off")).toBeVisible();

  // The entries belong to the platform, so they cannot be deleted one by one.
  await row(page, "spare").click();
  await page.keyboard.press("Delete");
  await expect(page.getByText("Delete its folder to remove them")).toBeVisible();
  await row(page, "proxmox").click();
  await page.keyboard.press("Delete");
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("Nothing here yet")).toBeVisible();
  expect(problems).toEqual([]);
});

test("vCenter machines connect directly, with the console in VMware's own programs", async ({ page }) => {
  await save("nodes", platform("vsphere", "https://127.0.0.1:8989", "demo"));
  await openApp(page);
  await refresh(page, "vsphere");
  await page.getByRole("button", { name: "Trust and connect" }).click();
  await expect(page.locator(".tree-row .power-on").first()).toBeVisible();
  const vm = (await api("vault.snapshot")).nodes.find((n: { remote?: { kind: string } }) => n.remote?.kind === "vm");
  await row(page, vm.name).first().click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Open in VMware Remote Console" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Delete…" })).toHaveCount(0);
  const popup = page.waitForEvent("popup");
  await page.getByRole("menuitem", { name: "Open the console in the browser" }).click();
  await (await popup).close();
});
