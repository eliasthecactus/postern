import { addServer, secretServer } from "./secretserver";
import { api, expect, live, openApp, PORT, screenText, test, testbed } from "./util";

const SERVER = PORT + 20;
let running: Awaited<ReturnType<typeof secretServer>>;
test.beforeEach(async () => {
  running = await secretServer(SERVER);
  await api("dev.website", { on: false });
});
test.afterEach(() => running.stop());

const PALETTE = process.platform === "darwin" ? "Meta+K" : "Control+Shift+K";

test("folders of a Secret Server are browsed and filtered", async ({ page }) => {
  await addServer(SERVER);
  const problems = await openApp(page);
  const secrets = page.getByRole("tree", { name: "Secrets" });
  const row = (name: string) => secrets.getByRole("treeitem", { name: new RegExp(`^${name}`) });
  await expect(row("Secret Server")).toBeVisible();
  await page.waitForTimeout(500);
  expect(running.asked).toEqual([]);

  await row("Secret Server").click();
  await row("Customers").click();
  await row("Linux").click();
  await expect(row("web01 root")).toBeVisible();
  await expect(row("Personal")).toBeVisible();
  await expect(row("Domain admin")).toHaveCount(0);

  // The keyboard gets everywhere too.
  await page.keyboard.press("ArrowDown");
  await expect(row("db01 behind the engine")).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  await expect(row("web01 root")).toHaveCount(0);

  await page.getByRole("textbox", { name: "Filter connections" }).fill("admin");
  await expect(row("Domain admin")).toBeVisible();
  await expect(row("Customers")).toHaveCount(0);
  await page.getByRole("button", { name: "Clear the filter" }).click();
  await expect(row("Customers")).toBeVisible();
  expect(problems).toEqual([]);
});

test("a search that would need a sign-in offers it", async ({ page }) => {
  await addServer(SERVER, { password: { $secret: "" } });
  await openApp(page);
  await page.keyboard.press(PALETTE);
  await page.keyboard.type("ssh://root:geheim@web");
  await page.waitForTimeout(500);
  expect(running.asked).toEqual([]);
  await page.getByRole("combobox").fill("domain");
  await page.getByRole("option", { name: "Search in Secret Server" }).click();
  await page.getByLabel("Password").fill("ss-pass");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("option", { name: "Domain admin" })).toBeVisible();
});

test("Enter never takes what was found for something else", async ({ page }) => {
  await addServer(SERVER);
  await openApp(page);
  const secret = page.getByRole("option", { name: "web01 root" });
  await page.keyboard.press(PALETTE);
  await page.keyboard.type("web0");
  await expect(secret).toBeVisible();
  // What still fits stays, without a gap until the server has answered.
  await page.keyboard.type("1");
  expect(await secret.isVisible()).toBe(true);
  await page.keyboard.press("Backspace");
  await page.keyboard.type("2");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(600);
  expect(running.asked.filter((a) => a.startsWith("GET /api/v1/secrets/"))).toEqual([]);
  await expect(page.getByRole("tab")).toHaveCount(0);
});

test("a secret becomes a connection, with its computer", async ({ page }) => {
  await addServer(SERVER);
  await openApp(page);
  const secrets = page.getByRole("tree", { name: "Secrets" });
  for (const name of ["Secret Server", "Customers", "Windows"]) await secrets.getByRole("treeitem", { name }).click();
  await secrets.getByRole("treeitem", { name: "Domain admin" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Save as a connection…" }).click();
  // An account of a domain is for many computers.
  await page.getByLabel("Computer").fill("srv07.corp.example");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByLabel("Host")).toHaveValue("srv07.corp.example");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("tree", { name: "Connections" }).getByText("Domain admin")).toBeVisible();
});

const GUID = "0f8fad5b-d9cb-469f-a165-70867728950e";
const website = (server = `http://127.0.0.1:${SERVER}`) =>
  api("dev.invoke", { args: [`sslauncher:///?ssurl=${encodeURIComponent(server)}&guid=${GUID}&type=ssh`] });

test("a launch on the website is a question here, and only when that is turned on", async ({ page }) => {
  await addServer(SERVER);
  await openApp(page);
  await website();
  await expect(page.getByText("You can allow that under PAM")).toBeVisible();
  expect(running.asked).toEqual([]);

  await api("dev.website", { on: true });
  await website("https://evil.example");
  await expect(page.getByText("evil.example")).toBeVisible();
  expect(running.asked).toEqual([]);

  await website();
  await expect(page.getByText("did not say of which secret")).toBeVisible();
  await expect(page.getByRole("option", { name: "web01 root" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("option", { name: "Door code" })).toHaveCount(0);
  await page.getByRole("combobox").fill("db01");
  await expect(page.getByRole("option")).toHaveText([/db01 behind the engine/]);
  // A key that is held down since before is no answer.
  await page.waitForTimeout(700);
  await page.getByRole("combobox").dispatchEvent("keydown", { key: "Enter", repeat: true });
  await page.waitForTimeout(200);
  await expect(page.getByRole("option")).toHaveCount(1);
  await expect(page.getByRole("tab")).toHaveCount(0);
});

test.describe("against real servers", () => {
  test.skip(!testbed, "needs scripts/testbed.sh and POSTERN_TESTBED=1");

  test("secrets open as sessions, straight and through an engine", async ({ page }) => {
    await addServer(SERVER);
    const problems = await openApp(page);
    await page.keyboard.press(PALETTE);
    await page.keyboard.type("web01");
    await expect(page.getByRole("option", { name: "web01 root" })).toBeVisible();
    await page.keyboard.press("Enter");
    await live(page);
    await page.keyboard.type("echo $((20+22))-ok\n");
    await expect.poll(() => screenText(page)).toContain("42-ok");
    // Reading it twice would be two entries in the audit log, and could mean two questions.
    expect(running.asked.filter((a) => a === "GET /api/v1/secrets/21")).toHaveLength(1);

    const secrets = page.getByRole("tree", { name: "Secrets" });
    for (const name of ["Secret Server", "Customers", "Linux"]) await secrets.getByRole("treeitem", { name }).click();
    await secrets.getByRole("treeitem", { name: "db01 behind the engine" }).dblclick();
    await expect(page.locator(".tab")).toHaveCount(2);
    await live(page);
    await page.keyboard.type("whoami\n");
    await expect.poll(() => screenText(page)).toMatch(/^demo$/m);
    expect(problems).toEqual([]);
  });

  test("a launch that Secret Server knows takes one key", async ({ page }) => {
    const session = {
      launcherSessionGuid: GUID,
      secretId: 21,
      secretName: "web01 root",
      machineName: "127.0.0.1:2201",
      userId: 4,
    };
    running.more["/api/v1/users/current"] = () => ({ id: 4, userName: "ada" });
    running.more["/api/v1/recorded-sessions"] = () => ({ records: [session] });
    await addServer(SERVER);
    await openApp(page);
    await api("dev.website", { on: true });
    await website();
    await expect(page.getByText("Press Enter to connect")).toBeVisible();
    await expect(page.getByRole("option")).toHaveText([/web01 root.*127\.0\.0\.1:2201/]);
    // Enter does nothing at first: it may have been meant for something else.
    await page.waitForTimeout(600);
    await page.keyboard.press("Enter");
    await live(page);
  });

  test("files and splits work with secrets as well", async ({ page }) => {
    await addServer(SERVER);
    await openApp(page);
    const secrets = page.getByRole("tree", { name: "Secrets" });
    for (const name of ["Secret Server", "Customers", "Linux"]) await secrets.getByRole("treeitem", { name }).click();
    const menu = async (item: string) => {
      await secrets.getByRole("treeitem", { name: "web01 root" }).click({ button: "right" });
      await page.getByRole("menuitem", { name: item, exact: true }).click();
    };
    await menu("Connect");
    await live(page);
    await menu("Open in a split");
    await expect(page.locator(".pane-head")).toHaveCount(2);
    await live(page);
    await menu("Browse files");
    await live(page);
    await expect(page.getByText("/home/demo")).toBeVisible();
  });
});
