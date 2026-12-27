import type { Locator, Page } from "@playwright/test";
import { connect, connection, expect, openApp, row, save, test } from "./util";

const local = (name: string) => connection(name, { protocol: "local", host: "", local: { shell: "/bin/sh" } });

type Spot = { x: number; y: number };

/** Drags from the middle of one thing to a spot of another, given in parts of its size. */
async function drag(page: Page, from: Locator, to: Locator, { x, y }: Spot, look?: () => Promise<void>) {
  const [a, b] = [(await from.boundingBox())!, (await to.boundingBox())!];
  await page.mouse.move(a.x + Math.min(60, a.width / 2), a.y + a.height / 2);
  await page.mouse.down();
  await page.mouse.move(b.x + b.width * x, b.y + b.height * y, { steps: 8 });
  await look?.();
  await page.mouse.up();
}

const pane = (page: Page, name: string) => page.locator(`.pane:not(.hidden)[aria-label="${name}"]`);
const head = (page: Page, name: string) => pane(page, name).locator(".pane-head");
const box = async (page: Page, name: string) => (await pane(page, name).boundingBox())!;
const tab = (page: Page, name: string) => page.getByRole("tab", { name });

test.beforeEach(async ({ page }) => {
  for (const name of ["one", "two", "three"]) await save("nodes", local(name));
  await openApp(page);
});

test("the open tab is dragged to a side, next to the one before it", async ({ page }) => {
  await connect(page, "one");
  await connect(page, "two");
  await drag(page, tab(page, "two"), page.locator(".workspace"), { x: 0.9, y: 0.5 }, async () => {
    await expect(page.locator(".drop-zone")).toBeVisible();
  });
  await expect(page.getByRole("tab")).toHaveCount(1);
  await expect(page.locator(".pane:not(.hidden)")).toHaveCount(2);
  const [one, two] = [await box(page, "one"), await box(page, "two")];
  expect(one.x).toBeLessThan(two.x);
  expect(Math.abs(one.width - two.width)).toBeLessThan(3);
  await expect(pane(page, "two")).toHaveClass(/focused/);
  await expect(page.locator(".drop-zone, .drag-shield")).toHaveCount(0);
});

test("a tab goes below a pane, and comes back out", async ({ page }) => {
  await connect(page, "one");
  await connect(page, "two");
  await drag(page, tab(page, "one"), pane(page, "two"), { x: 0.5, y: 0.9 });
  expect((await box(page, "one")).y).toBeGreaterThan((await box(page, "two")).y);

  // By its title, back into the tabs. Both sessions stay alive.
  await drag(page, head(page, "one"), page.locator(".tabs"), { x: 0.9, y: 0.5 });
  await expect(page.getByRole("tab")).toHaveCount(2);
  await expect(tab(page, "one")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".pane:not(.hidden)")).toHaveCount(1);
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
  await tab(page, "two").click();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
});

test("panes change places by their titles", async ({ page }) => {
  await connect(page, "one");
  await connect(page, "two");
  await drag(page, tab(page, "two"), page.locator(".workspace"), { x: 0.9, y: 0.5 });
  await drag(page, head(page, "two"), pane(page, "one"), { x: 0.1, y: 0.5 });
  await expect.poll(async () => (await box(page, "two")).x < (await box(page, "one")).x).toBe(true);
  await drag(page, head(page, "two"), pane(page, "one"), { x: 0.5, y: 0.95 });
  await expect.poll(async () => (await box(page, "two")).y > (await box(page, "one")).y).toBe(true);
  await expect(page.getByRole("tab")).toHaveCount(1);
});

test("a connection is dragged from the tree next to a session", async ({ page }) => {
  await connect(page, "one");
  await drag(page, row(page, "three"), pane(page, "one"), { x: 0.1, y: 0.5 });
  await expect(page.locator(".pane:not(.hidden)")).toHaveCount(2);
  expect((await box(page, "three")).x).toBeLessThan((await box(page, "one")).x);
  // The tree itself is as before.
  await expect(page.getByRole("treeitem")).toHaveText([/^one/, /^three/, /^two/]);
});

test("the only tab asks what to put next to it", async ({ page }) => {
  await connect(page, "one");
  await drag(page, tab(page, "one"), page.locator(".workspace"), { x: 0.9, y: 0.5 });
  await page.keyboard.type("two");
  await page.keyboard.press("Enter");
  await expect(page.locator(".pane:not(.hidden)")).toHaveCount(2);
  // It was dragged to the right, so the new one is on the left.
  expect((await box(page, "two")).x).toBeLessThan((await box(page, "one")).x);
});

test("Escape and a drop elsewhere change nothing", async ({ page }) => {
  await connect(page, "one");
  await connect(page, "two");
  await drag(page, tab(page, "two"), page.locator(".workspace"), { x: 0.9, y: 0.5 }, () =>
    page.keyboard.press("Escape"),
  );
  await expect(page.locator(".drop-zone, .drag-shield")).toHaveCount(0);
  await drag(page, tab(page, "two"), page.locator(".statusbar"), { x: 0.5, y: 0.5 });
  await expect(page.getByRole("tab")).toHaveCount(2);
});

test("a tab opens when something rests on it", async ({ page }) => {
  await connect(page, "one");
  await connect(page, "two");
  await connect(page, "three");
  const target = (await tab(page, "one").boundingBox())!;
  await drag(page, row(page, "two"), pane(page, "three"), { x: 0.5, y: 0.5 }, async () => {
    await page.mouse.move(target.x + 30, target.y + 10);
    await expect(tab(page, "one")).toHaveAttribute("aria-selected", "true");
    const area = await box(page, "one");
    await page.mouse.move(area.x + area.width * 0.9, area.y + area.height / 2, { steps: 4 });
  });
  await expect(page.locator(".pane:not(.hidden)")).toHaveCount(2);
  await expect(page.getByRole("tab")).toHaveCount(3);
});
