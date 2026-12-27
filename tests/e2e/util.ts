import { test as base, expect, type Page } from "@playwright/test";

/** Every group of tests has an engine of its own. */
export const PORT = 14310 + Number(process.env.POSTERN_GROUP ?? 0) * 1000;
const BRIDGE = `http://127.0.0.1:${PORT}`;
export const PASSWORD = "correct horse battery";
export const testbed = !!process.env.POSTERN_TESTBED;

export async function api<T = any>(method: string, params: object = {}, bridge = BRIDGE): Promise<T> {
  const response = await fetch(`${bridge}/rpc/${method}?token=${process.env.POSTERN_TOKEN}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(params),
  });
  const body = await response.json();
  if (!response.ok) throw new Error(`${method}: ${body.message}`);
  return body;
}

export const save = (collection: string, item: object) => api<string>("item.save", { collection, item });

export const login = (user = "demo", password = `${user}-pass`) => ({
  mode: "inline",
  username: user,
  password: { $secret: password },
});

export const connection = (name: string, more: object) => ({ kind: "connection", name, host: "127.0.0.1", ...more });

/** A fresh vault for every test, and settings that do not depend on the one before. */
export const test = base.extend<{ vault: undefined }>({
  vault: [
    // biome-ignore lint/correctness/noEmptyPattern: Playwright needs the destructuring
    async ({}, use, info) => {
      const path = `${process.cwd()}/target/e2e/${info.testId}-${Date.now()}.postern`;
      await api("vault.lock");
      await api("vault.create", { path, name: "Demo", password: PASSWORD });
      await api("settings.set", { patch: { autoLockMinutes: 0, ui: {} } });
      await use(undefined);
    },
    { auto: true },
  ],
});

export async function openApp(page: Page) {
  const problems: string[] = [];
  page.on("pageerror", (e) => problems.push(String(e)));
  page.on("console", (m) => m.type() === "error" && problems.push(m.text()));
  await page.goto("/");
  await expect(page.getByRole("tree", { name: "Connections" })).toBeVisible();
  return problems;
}

export const row = (page: Page, name: string) => page.getByRole("treeitem", { name: new RegExp(`^${name}`) });

/** The text of the focused terminal. */
export const screenText = (page: Page) =>
  page.evaluate(() => {
    const { handles, focusedView } = (window as any).postern;
    return (handles.get(focusedView()?.id)?.text?.() ?? "") as string;
  });

/** Opens a connection from the tree and waits until it is live. */
export async function connect(page: Page, name: string) {
  await row(page, name).dblclick();
  await live(page);
}

/** Agrees to a server or a program that is new, and waits until the session is live. */
export async function live(page: Page) {
  const trust = page.getByRole("button", { name: /^(Trust and connect|Run it)$/ });
  const lamp = page.locator(".statusbar .lamp.connected");
  await expect(trust.or(lamp).first()).toBeVisible();
  if (await trust.isVisible()) await trust.click();
  await expect(lamp).toBeVisible();
}

/** How many pixels of the visible remote screen are not black. A screen can consist of several layers. */
export const litPixels = (page: Page) =>
  page.evaluate(() => {
    let lit = 0;
    for (const source of document.querySelectorAll<HTMLCanvasElement>(".pane:not(.hidden) .screen canvas")) {
      if (!source.width || !source.height) continue;
      const copy = document.createElement("canvas");
      copy.width = source.width;
      copy.height = source.height;
      const context = copy.getContext("2d")!;
      context.drawImage(source, 0, 0);
      const { data } = context.getImageData(0, 0, copy.width, copy.height);
      for (let i = 0; i < data.length; i += 4) if (data[i] || data[i + 1] || data[i + 2]) lit++;
    }
    return lit;
  });

export { expect };
