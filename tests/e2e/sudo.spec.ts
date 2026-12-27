import type { Page } from "@playwright/test";
import { api, connect, connection, expect, login, openApp, PASSWORD, save, screenText, test, testbed } from "./util";

test.skip(!testbed, "needs scripts/testbed.sh and POSTERN_TESTBED=1");

const offer = (page: Page) => page.getByText("sudo asks for the password");
const ui = (sudo: string) => api("settings.set", { patch: { ui: { sudo } } });
const asked = async (page: Page, times: number) =>
  expect.poll(async () => (await screenText(page)).split("password for").length - 1).toBe(times);

async function start(page: Page, auth: object = login()) {
  await save("nodes", connection("web01", { port: 2201, auth }));
  await openApp(page);
  await connect(page, "web01");
}

test("sudo gets the password after a click", async ({ page }) => {
  await start(page);
  await page.keyboard.type("sudo id -un\n");
  await expect(offer(page)).toBeVisible();
  await page.getByRole("button", { name: "Type it" }).click();
  await expect.poll(() => screenText(page)).toMatch(/\nroot\n/);
  await expect(offer(page)).toHaveCount(0);
  expect(await screenText(page)).not.toContain("demo-pass");
});

test("whoever starts to type gets no offer in between", async ({ page }) => {
  await start(page);
  await page.keyboard.type("sudo id -un\n");
  await expect(offer(page)).toBeVisible();
  await page.keyboard.type("de");
  await expect(offer(page)).toHaveCount(0);
  await page.keyboard.type("mo-pass\n");
  await expect.poll(() => screenText(page)).toMatch(/\nroot\n/);
});

test("the shortcut answers sudo, and asks first where nothing wants a password", async ({ page }) => {
  await start(page);
  const shortcut = process.platform === "darwin" ? "Meta+P" : "Control+Shift+P";
  await page.keyboard.press(shortcut);
  await expect(page.getByRole("dialog")).toContainText("may show up on the screen");
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.keyboard.type("sudo id -un\n");
  await expect(offer(page)).toBeVisible();
  await page.keyboard.press(shortcut);
  await expect.poll(() => screenText(page)).toMatch(/\nroot\n/);
  expect(await screenText(page)).not.toContain("demo-pass");
});

test("a password that was typed to sign in works too, until the lock", async ({ page }) => {
  await save("nodes", connection("web01", { port: 2201, auth: { mode: "prompt", username: "demo" } }));
  await openApp(page);
  await page.getByRole("treeitem", { name: /^web01/ }).dblclick();
  await page.getByRole("button", { name: "Trust and connect" }).click();
  await page.getByRole("dialog").locator("input[type=password]").fill("demo-pass");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  await page.keyboard.type("sudo id -un\n");
  await page.getByRole("button", { name: "Type it" }).click();
  await expect.poll(() => screenText(page)).toMatch(/\nroot\n/);
});

test("typed right away, it is typed once per command and never for others", async ({ page }) => {
  await ui("type");
  await start(page);
  await page.keyboard.type("sudo id -un\n");
  await expect.poll(() => screenText(page)).toMatch(/\nroot\n/);

  // Another person's password, and a question that comes out of nowhere.
  await page.keyboard.type("clear; printf '[sudo] password for root: '; read -r x; echo \"got<$x>\"\n");
  await asked(page, 1);
  await page.waitForTimeout(600);
  await expect(offer(page)).toHaveCount(0);
  await page.keyboard.type("\n");
  await expect.poll(() => screenText(page)).toContain("got<>");

  // A refused password is not sent again.
  await page.keyboard.type(
    "clear; for i in 1 2; do printf '[sudo] password for demo: '; read -r x; echo \"$i<$x>\"; done\n",
  );
  await expect.poll(() => screenText(page)).toContain("1<demo-pass>");
  await page.waitForTimeout(600);
  expect(await screenText(page)).not.toContain("2<");
  await expect(offer(page)).toHaveCount(0);
});

test("a question that names nobody is offered, but never answered by itself", async ({ page }) => {
  await ui("type");
  await start(page);
  await page.keyboard.type("clear; printf '[sudo: authenticate] Password: '; read -r x; echo \"got<$x>\"\n");
  await expect(offer(page)).toBeVisible();
  await page.waitForTimeout(400);
  expect(await screenText(page)).not.toContain("got<");
});

test("an offer from before the lock does not outlive its question", async ({ page }) => {
  await start(page);
  await page.keyboard.type("clear; printf '[sudo] password for demo: '; sleep 2; echo; echo gave-up\n");
  await expect(offer(page)).toBeVisible();
  await api("vault.lock");
  await page.waitForTimeout(2500);
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("tree", { name: "Connections" })).toBeVisible();
  expect(await screenText(page)).toContain("gave-up");
  await expect(offer(page)).toHaveCount(0);
});

test("the offer comes back on the last line of tmux", async ({ page }) => {
  await start(page);
  // Every prompt is on the same line then.
  await page.keyboard.type("tmux new 'PS1=\"ready> \" bash --norc'\n");
  await expect.poll(() => screenText(page)).toContain("ready>");
  await page.keyboard.type("seq 100\n");
  for (let i = 0; i < 2; i++) {
    await page.keyboard.type(`sudo echo round-$((${i}+5))\n`);
    await expect(offer(page)).toBeVisible();
    await page.getByRole("button", { name: "Type it" }).click();
    await expect.poll(() => screenText(page)).toContain(`round-${i + 5}`);
  }
  await page.keyboard.type("exit\n");
});

test("switched off, nothing happens", async ({ page }) => {
  await ui("off");
  await start(page);
  await page.keyboard.type("sudo id -un\n");
  await asked(page, 1);
  await page.waitForTimeout(400);
  await expect(offer(page)).toHaveCount(0);
});
