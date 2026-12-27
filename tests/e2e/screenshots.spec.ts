import type { Page } from "@playwright/test";
import { addServer, secretServer } from "./secretserver";
import { ben, emptyBen, server, startBen, stopAll } from "./server";
import { api, connect, expect, litPixels, openApp, PORT, row, save, screenText, test } from "./util";

test.skip(!process.env.POSTERN_SCREENSHOTS, "only for scripts/screenshots.sh");
// The emulated scale factor does not reach WebGL canvases, so the browser itself runs at double resolution.
test.use({
  viewport: null,

  launchOptions: { args: ["--force-device-scale-factor=2", "--window-size=1280,800"] },
});

test.afterAll(stopAll);

const host = (name: string) => `${name}.example.com`;

async function demo() {
  const proxy = {
    mode: "socks5",
    host: "127.0.0.1",
    port: 11080,
    username: "proxy",
    password: { $secret: "proxy-pass" },
  };
  const provider = await save("providers", {
    name: "Secret Server",
    kind: "secretServer",
    method: "password",
    url: "https://vault.example.com/SecretServer",
    username: "ops",
  });
  const team = await save("nodes", {
    kind: "folder",
    name: "Example AG",
    order: 1,
    via: proxy,
    auth: { mode: "inline", username: "demo", password: { $secret: "demo-pass" } },
  });
  const zurich = await save("nodes", { kind: "folder", name: "Zürich", parent: team, order: 1, color: "#5b9be6" });
  const bern = await save("nodes", { kind: "folder", name: "Bern", parent: team, order: 2, color: "#5fb878" });
  const lab = await save("nodes", { kind: "folder", name: "Lab", order: 2 });
  const add = (parent: string, name: string, order: number, more: object = {}) =>
    save("nodes", { kind: "connection", parent, name, host: host(name), order, ...more });
  await add(zurich, "web-01", 1, { favorite: true });
  await add(zurich, "web-02", 2);
  await add(zurich, "db-01", 3, { favorite: true, color: "#c98bdb" });
  await add(zurich, "files", 4, { protocol: "sftp" });
  await add(zurich, "dc-01", 5, {
    protocol: "rdp",
    favorite: true,
    rdp: { nla: false, clipboard: false, sound: false },
  });
  await add(bern, "bastion", 1, { favorite: true });
  await add(bern, "kiosk", 2, { protocol: "vnc", port: 5902 });
  await add(bern, "core-switch", 3, { protocol: "telnet", port: 2301 });
  await add(bern, "ups", 4, { protocol: "web", host: "", web: { url: "https://ups.example.com" } });
  await add(lab, "router console", 1, {
    protocol: "serial",
    host: "",
    auth: { mode: "none" },
    serial: { device: "/dev/ttyUSB0" },
  });
  await add(lab, "this computer", 2, { protocol: "local", host: "", auth: { mode: "none" } });
  await save("credentials", {
    name: "Domain admin",
    source: {
      type: "pam",
      providerId: provider,
      secretId: "4711",
      label: "EXAMPLE\\administrator",
      username: "",
      domain: "",
    },
  });
  await save("credentials", {
    name: "Linux servers",
    source: { type: "login", username: "ops", password: { $secret: "x" }, privateKey: { $secret: "x" } },
  });
  await save("snippets", { name: "Disk use", body: "df -h", sendEnter: true });
}

async function theme(kind: "dark" | "light") {
  await api("settings.set", {
    patch: { autoLockMinutes: 0, ui: { theme: kind, scheme: kind === "dark" ? "Postern" : "Postern Light" } },
  });
}

const shoot = (page: Page, name: string) => page.screenshot({ path: `target/shots/${name}.png` });

/** The prompt and commands of a normal morning. */
async function work(page: Page, commands: string[]) {
  for (const command of commands) {
    await page.keyboard.type(`${command}\n`);
    await page.waitForTimeout(250);
  }
}

for (const kind of ["dark", "light"] as const) {
  test(`main window, ${kind}`, async ({ page }) => {
    test.setTimeout(90_000);
    await demo();
    await theme(kind);
    await page.emulateMedia({ colorScheme: kind });
    await openApp(page);
    await connect(page, "web-01");
    await work(page, ["cat config/nginx.conf", "ls -lh backups"]);
    await expect.poll(() => screenText(page)).toContain("shop-2026-12-26");
    await page.getByRole("button", { name: "Split right" }).click();
    await page.keyboard.type("db-01");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("button", { name: "Trust and connect" })).toBeEnabled();
    await page.getByRole("button", { name: "Trust and connect" }).click();
    await expect(page.locator(".pane-head .arch.lit")).toHaveCount(2);
    await work(page, ["htop"]);
    await connect(page, "dc-01");
    await expect.poll(() => litPixels(page)).toBeGreaterThan(200_000);
    await page.waitForTimeout(2500);
    await shoot(page, `rdp-${kind}`);
    await connect(page, "kiosk");
    await row(page, "web-01").click();
    await page.getByRole("tab").first().click();
    await page.waitForTimeout(800);
    await shoot(page, `main-${kind}`);
    if (kind === "light") return;

    await connect(page, "files");
    const files = page.getByLabel("Files", { exact: true });
    await files.getByText("backups", { exact: true }).dblclick();
    await expect(files).toContainText("shop-2026-12-26");
    await shoot(page, "files");

    await page.getByRole("button", { name: "Start page" }).click();
    await shoot(page, "start");
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: /^Connect \(/ }).click();
    await page.keyboard.type("web");
    await page.waitForTimeout(200);
    await shoot(page, "palette");
    await page.keyboard.press("Escape");

    await row(page, "Zürich").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Edit…" }).click();
    await page.getByRole("button", { name: "Login", exact: true }).click();
    await page.getByLabel("Login", { exact: true }).selectOption("pam");
    await page.waitForTimeout(200);
    await shoot(page, "pam-login");
    await page.keyboard.press("Escape");

    await page.getByRole("button", { name: /^Settings/ }).click();
    await page.getByRole("button", { name: "Import and export" }).click();
    await shoot(page, "import");
    await page.getByRole("button", { name: "PAM and passwords" }).click();
    await shoot(page, "providers");
    await page.getByRole("button", { name: "Security", exact: true }).click();
    await shoot(page, "security");
  });
}

test("first contact with a server", async ({ page }) => {
  await demo();
  await theme("dark");
  await openApp(page);
  await row(page, "web-02").dblclick();
  await expect(page.getByRole("button", { name: "Trust and connect" })).toBeEnabled();
  await page.waitForTimeout(700);
  await shoot(page, "host-key");
});

test("secrets of a Secret Server", async ({ page }) => {
  const vault = await secretServer(PORT + 20);
  await addServer(PORT + 20);
  await theme("dark");
  for (const [order, name] of ["web-01", "web-02", "dc-01"].entries())
    await save("nodes", { kind: "connection", name, host: host(name), order, favorite: true });
  await openApp(page);
  const secret = (name: string) => page.getByRole("tree", { name: "Secrets" }).getByRole("treeitem", { name });
  for (const name of ["Secret Server", "Customers", "Linux", "Windows"]) await secret(name).click();
  await secret("web01 root").click({ button: "right", position: { x: 215, y: 12 } });
  await page.waitForTimeout(300);
  await shoot(page, "secrets");
  vault.stop();
});

test("a shared vault", async ({ page }) => {
  await startBen();
  await emptyBen();
  const key = await server(7443, "--plain");
  await demo();
  await theme("dark");
  const node = (await api("vault.snapshot")).nodes.find((n: { name: string }) => n.name === "Example AG");
  const id = await api("share.create", { server: "http://localhost:7443", key, name: "Example AG", me: "Olga" });
  await api("share.fill", { id, folder: node.id, logins: true });
  const invite = { id, uses: 1, days: 7 };
  for (const [name, role] of [
    ["Ben", "editor"],
    ["Cleo", "viewer"],
    ["Dan", "viewer"],
  ]) {
    const code = await api("share.invite", { ...invite, role, approval: name === "Dan" });
    await ben("share.join", { code, me: name });
    if (name !== "Dan") await emptyBen();
  }
  await openApp(page);
  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Shared vaults" }).click();
  await expect(page.getByRole("button", { name: "Let in" })).toBeVisible();
  await shoot(page, "shares");
});
