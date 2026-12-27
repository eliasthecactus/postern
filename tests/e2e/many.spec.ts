import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import type { Page } from "@playwright/test";
import { api, connect, connection, expect, login, openApp, row, save, screenText, test, testbed } from "./util";

test.skip(!testbed, "needs scripts/testbed.sh and POSTERN_TESTBED=1");

const ssh = (name: string, more: object = {}) => connection(name, { port: 2201, auth: login(), ...more });
const here = (page: Page) => page.getByLabel("Files of this computer", { exact: true });
const there = (page: Page) => page.getByLabel("Files", { exact: true });

/** Brings one of the two lists to a folder. */
async function go(page: Page, half: "first" | "last", path: string) {
  await page.getByRole("button", { name: "Go to path" })[half]().click();
  await page.getByRole("dialog").getByLabel("Path").fill(path);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

/** Two lists next to each other, both in an empty folder of this test. */
async function sideBySide(page: Page, name: string) {
  const folder = `${process.cwd()}/target/e2e/${name}`;
  mkdirSync(folder, { recursive: true });
  await save("nodes", ssh("web01", { protocol: "sftp" }));
  const problems = await openApp(page);
  await connect(page, "web01");
  await page.getByRole("button", { name: "Show this computer beside it" }).click();
  await expect(here(page)).toBeVisible();
  await page.getByRole("button", { name: "New folder" }).last().click();
  await page.getByRole("dialog").locator("input").fill(name);
  await page.keyboard.press("Enter");
  await there(page).getByText(name).dblclick();
  await expect(there(page)).toContainText("This folder is empty.");
  await go(page, "first", folder);
  return { folder, problems };
}

test("files go from one list to the other and back", async ({ page }) => {
  const name = `both-${Date.now()}`;
  writeFileSync(
    `${(mkdirSync(`target/e2e/${name}`, { recursive: true }), `target/e2e/${name}`)}/plan.txt`,
    "from here",
  );
  const { folder, problems } = await sideBySide(page, name);

  await here(page).getByText("plan.txt").click();
  await page.getByRole("button", { name: "Copy the selection to the server" }).click();
  await expect(there(page)).toContainText("plan.txt");
  await there(page).getByText("plan.txt").dblclick();
  await expect(page.getByLabel("File contents")).toHaveValue("from here");
  await page.getByLabel("File contents").fill("changed there");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.getByText("Saved on the server.")).toBeVisible();
  await page.keyboard.press("Escape");

  // The file is there already, so there is a question first, and "keep both" loses neither.
  await there(page).getByText("plan.txt").click();
  await page.getByRole("button", { name: "Copy the selection to this computer" }).click();
  await expect(page.getByRole("dialog")).toContainText("plan.txt");
  await page.screenshot({ path: "target/shots/files-replace.png" });
  await page
    .getByRole("dialog")
    .getByRole("button", { name: /keep both/i })
    .click();
  await expect(here(page).locator("tbody tr")).toHaveCount(2);
  expect(readFileSync(`${folder}/plan.txt`, "utf8")).toBe("from here");
  await page.screenshot({ path: "target/shots/files-beside.png" });
  expect(problems).toEqual([]);
});

test("a folder is made like the other, after showing what will happen", async ({ page }) => {
  const name = `sync-${Date.now()}`;
  mkdirSync(`target/e2e/${name}/css`, { recursive: true });
  writeFileSync(`target/e2e/${name}/index.html`, "<h1>new</h1>");
  writeFileSync(`target/e2e/${name}/css/main.css`, "body{}");
  const { problems } = await sideBySide(page, name);
  await page.getByRole("button", { name: "New folder" }).last().click();
  await page.getByRole("dialog").locator("input").fill("leftover");
  await page.keyboard.press("Enter");
  await expect(there(page)).toContainText("leftover");

  await page.getByRole("button", { name: "Synchronise folders…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("2 new, 0 changed");
  await expect(dialog).toContainText("css/main.css");
  await page.screenshot({ path: "target/shots/sync.png" });
  await dialog.getByRole("button", { name: "Copy 2 files" }).click();
  await expect(there(page)).toContainText("index.html");
  await expect(there(page)).toContainText("leftover");

  await page.getByRole("button", { name: "Synchronise folders…" }).click();
  await expect(dialog).toContainText("0 new, 0 changed, 1 only in the target");
  await expect(dialog).toContainText("There is nothing to copy.");
  await dialog.getByRole("switch", { name: /Delete what is only in the target/ }).click();
  await dialog.getByRole("button", { name: "Delete 1" }).click();
  await expect(there(page).getByText("leftover")).toHaveCount(0);
  await expect(there(page)).toContainText("css");
  expect(problems).toEqual([]);
});

test("a command runs on many servers and shows who failed", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await save("nodes", ssh("web02"));
  await save("nodes", ssh("wrong", { auth: login("demo", "not-the-password") }));
  await save("snippets", { name: "Say hello", body: "echo {ask:Word} from {name}" });
  const problems = await openApp(page);
  // Nobody watches the servers of a run one by one, so an unknown key is agreed to before.
  await connect(page, "web01");
  await row(page, "web01").click();
  for (const name of ["web02", "wrong"]) await row(page, name).click({ modifiers: ["ControlOrMeta"] });
  await row(page, "web02").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Run a command…" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Snippet").selectOption({ label: "Say hello" });
  await expect(dialog.getByLabel("Command")).toHaveValue("echo {ask:Word} from {name}");
  await page.screenshot({ path: "target/shots/runner.png" });
  await dialog.getByRole("button", { name: "Run on 3" }).click();
  await page.getByLabel("Word", { exact: true }).fill("hi");
  await page.keyboard.press("Enter");

  const answers = page.getByRole("log", { name: "Answers" });
  await expect(answers).toContainText("hi from web01");
  await expect(answers).toContainText("hi from web02");
  // A stored password that is wrong leads to a question. Without an answer, that server is left out.
  await page
    .getByRole("dialog", { name: "Password for demo@127.0.0.1" })
    .getByRole("button", { name: "Cancel" })
    .click();
  await expect(answers.locator("section").filter({ hasText: "wrong" })).toHaveAttribute("data-state", "cancelled");
  await page.screenshot({ path: "target/shots/answers.png" });
  await expect(page.getByRole("button", { name: "Again on the 1 that failed" })).toBeVisible();
  await page.getByRole("button", { name: "Open a terminal on web02" }).click();
  await expect.poll(() => screenText(page)).toContain("$");
  expect((await api("vault.snapshot")).nodes).toHaveLength(3);
  expect(problems).toEqual([]);
});
