import { api, connect, connection, expect, live, openApp, save, screenText, test } from "./util";

const local = (name: string) => connection(name, { protocol: "local", host: "", local: { shell: "/bin/sh" } });

test("bold text looks the same when its font arrives late", async ({ page }) => {
  await openApp(page);
  await save("nodes", local("shell"));
  const draw = async () => {
    await connect(page, "shell");
    const show = async (text: string) => {
      await page.keyboard.type(`clear; printf '\\033[?25l\\033[1m${text}\\033[0m'; read -r x\n`);
      await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${text}`));
    };
    // The first letters are drawn before the font is there, and used again for the second text.
    await show("core");
    await page.evaluate(() => document.fonts.load('700 13px "JetBrains Mono"'));
    await page.keyboard.type("\n");
    await show("config container");
    await page.waitForTimeout(300);
    return page.locator(".pane:not(.hidden) .xterm-screen").screenshot();
  };
  await page.route(/jetbrains-mono.*700.*woff2/, async (route) => {
    await new Promise((r) => setTimeout(r, 4000));
    await route.continue();
  });
  await page.reload();
  const late = await draw();
  await page.unroute(/jetbrains-mono.*700.*woff2/);
  await page.keyboard.type("\nexit\n");
  await api("vault.snapshot");
  await page.reload();
  await page.evaluate(() => document.fonts.load('700 13px "JetBrains Mono"'));
  const early = await draw();
  expect(late.equals(early)).toBe(true);
});

const ENTER = process.platform === "darwin" ? "Meta+Enter" : "Control+Shift+Enter";

test("full screen shows one session and nothing else", async ({ page }) => {
  const problems = await openApp(page);
  await save("nodes", local("one"));
  await save("nodes", local("two"));
  await connect(page, "one");
  await page.getByRole("button", { name: "Split right" }).click();
  await page.keyboard.type("two");
  await page.keyboard.press("Enter");
  await expect(page.locator(".pane-head")).toHaveCount(2);
  await live(page);
  const panes = page.locator(".pane:not(.hidden)");
  await expect(panes).toHaveCount(2);

  await page.keyboard.press(ENTER);
  await expect(panes).toHaveCount(1);
  for (const part of [".sidebar", ".tabbar", ".statusbar", ".pane-head"])
    await expect(page.locator(part).filter({ visible: true })).toHaveCount(0);
  const window = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }));
  await expect.poll(() => panes.boundingBox()).toMatchObject({ x: 0, y: 0, ...window });
  // The program inside knows the new size, and the keyboard still goes to it.
  await page.keyboard.type("stty size\n");
  await expect.poll(async () => Number(/(\d+) \d+/.exec(await screenText(page))?.[1])).toBeGreaterThan(30);

  await page.keyboard.press(ENTER);
  await expect(panes).toHaveCount(2);
  await expect(page.locator(".sidebar")).toBeVisible();

  // Keys for all panes go only to the one that is there to see.
  const all = page.getByRole("button", { name: "Type into all panes of this tab" });
  await all.click();
  await panes.last().click();
  await page.keyboard.press(ENTER);
  await expect(page.getByText("your keys go to this session only")).toBeVisible();
  await page.keyboard.type("echo alone\n");
  await expect.poll(() => screenText(page)).toMatch(/^alone$/m);
  await page.keyboard.press(ENTER);
  await expect(panes).toHaveCount(2);
  await page.keyboard.type("echo both\n");
  const showing = (line: string) =>
    page.evaluate((line) => {
      const views: { text?: () => string }[] = [...(window as any).postern.handles.values()];
      return views.filter((v) => v.text?.().split("\n").includes(line)).length;
    }, line);
  await expect.poll(() => showing("both")).toBe(2);
  expect(await showing("alone")).toBe(1);
  await all.click();

  // The pointer finds the way back as well.
  await page.getByRole("button", { name: /^Only this session/ }).click();
  await expect(panes).toHaveCount(1);
  const back = page.getByRole("button", { name: "Leave full screen" });
  await page.mouse.move(400, 300);
  await expect(back).toBeHidden();
  await page.mouse.move(400, 0);
  await back.click();
  await expect(page.locator(".tabbar")).toBeVisible();

  // Nothing is left to show when its session closes.
  await page.keyboard.press(ENTER);
  await expect(panes).toHaveCount(1);
  await page.evaluate(() => (window as any).postern.setStore({ section: "appearance" }));
  await expect(page.locator(".sidebar")).toBeVisible();
  expect(problems).toEqual([]);
});
