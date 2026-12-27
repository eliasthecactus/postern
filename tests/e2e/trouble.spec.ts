import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import net from "node:net";
import type { Page } from "@playwright/test";
import { ben, emptyBen, server, startBen, stopAll } from "./server";
import { api, connection, expect, login, openApp, row, save, test } from "./util";

const servers: (Server | net.Server)[] = [];
test.beforeAll(startBen);
test.beforeEach(emptyBen);
test.afterAll(() => {
  stopAll();
  for (const s of servers) s.close();
});

/** What the app sent through the tunnel of the Guacamole below. */
let heard = "";
/** Guacamole's protocol: every part with its length in front. */
const say = (...parts: string[]) => `${parts.map((p) => `${p.length}.${p}`).join(",")};`;

/** A Guacamole with one connection, which says what the test wants. */
async function guacamole(name: string, tunnel = ""): Promise<string> {
  const tree = { childConnections: [{ name, identifier: "1", protocol: "ssh" }] };
  const http = createServer((request, response) => {
    response.setHeader("content-type", "application/json");
    const token = { authToken: "T", dataSource: "db", availableDataSources: [] };
    const answer = request.url!.endsWith("/api/tokens") ? token : request.url!.includes("/tree") ? tree : {};
    response.end(JSON.stringify(answer));
  });
  http.on("upgrade", (request, socket) => {
    const key = `${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`;
    const accept = createHash("sha1").update(key).digest("base64");
    socket.write(
      `HTTP/1.1 101 x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\nSec-WebSocket-Protocol: guacamole\r\n\r\n`,
    );
    const body = Buffer.from(tunnel);
    socket.write(Buffer.concat([Buffer.from([0x81, 126, body.length >> 8, body.length & 255]), body]));
    socket.on("error", () => {});
    socket.on("data", (data: Buffer) => {
      for (let at = 0; at + 6 <= data.length; ) {
        let length = data[at + 1] & 127;
        let from = at + 2;
        if (length === 126) {
          length = data.readUInt16BE(from);
          from += 2;
        }
        const mask = data.subarray(from, from + 4);
        heard += Buffer.from(data.subarray(from + 4, from + 4 + length).map((b, i) => b ^ mask[i % 4])).toString();
        at = from + 4 + length;
      }
    });
  });
  await new Promise<void>((done) => http.listen(0, "127.0.0.1", done));
  servers.push(http);
  return `http://127.0.0.1:${(http.address() as net.AddressInfo).port}`;
}
const folder = (name: string, url: string, more = {}) => ({
  name,
  kind: "folder",
  platform: { kind: "guacamole", url, auth: login(), autoRefresh: false },
  ...more,
});

type Entry = { id: string; name: string; host: string; notes: string; share: string | null; parent: string };
const entry = async (name: string, ask = api): Promise<Entry> =>
  (await ask("vault.snapshot")).nodes.find((n: Entry) => n.name === name);

const pick = async (page: Page, name: string, item: string | RegExp) => {
  await row(page, name).click({ button: "right" });
  await page.getByRole("menuitem", { name: item }).click();
};

/** A shared vault of Ben, with one entry that Olga can edit too. */
async function team(port: number, more: object = {}) {
  const key = await server(port, "--plain");
  const id = await ben<string>("share.create", { server: `http://127.0.0.1:${port}`, key, name: "Team", me: "Ben" });
  await ben("item.save", { collection: "nodes", item: connection("web01", { parent: id, ...more }) });
  const code = await ben<string>("share.invite", { id, role: "editor", approval: false, uses: 1, days: 1 });
  await api("share.join", { code, me: "Olga" });
  await expect.poll(async () => !!(await entry("web01"))).toBe(true);
}

test("an open editor does not undo what a colleague changes meanwhile", async ({ page }) => {
  await team(14361, { host: "old.lan" });
  await openApp(page);
  await pick(page, "web01", /^Edit/);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Host")).toHaveValue("old.lan");
  await ben("item.save", { collection: "nodes", item: { ...(await entry("web01", ben)), host: "new.lan" } });
  const known = () =>
    page.evaluate(() => (window as any).postern.getStore().doc.nodes.find((n: any) => n.name === "web01").host);
  await expect.poll(known).toBe("new.lan");
  await dialog.getByRole("button", { name: "Notes" }).click();
  await dialog.getByLabel("Notes").fill("only a note");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(async () => (await entry("web01", ben)).notes).toBe("only a note");
  expect((await entry("web01", ben)).host).toBe("new.lan");
});

test("asks before a login of our own goes to another address", async ({ page }) => {
  await team(14362, { protocol: "rdp", host: "127.0.0.1", port: 9 });
  const mine = await entry("web01");
  await save("nodes", { ...mine, ownAuth: login("olga", "olgas-password") });
  await openApp(page);
  // We typed the login for this address ourselves.
  await row(page, "web01").dblclick();
  await expect(page.locator(".card .message")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await ben("item.save", { collection: "nodes", item: { ...(await entry("web01", ben)), host: "localhost" } });
  await expect.poll(async () => (await entry("web01")).host).toBe("localhost");
  const dialog = page.getByRole("dialog");
  await page.getByRole("button", { name: "Connect again" }).click();
  await expect(dialog).toContainText("Connect to web01 like this?");
  await expect(dialog).toContainText("localhost:9");
  await page.screenshot({ path: "test-results/agree.png" });
  await expect(dialog).toContainText("Login: your own");
  await expect(dialog).not.toContainText("olgas-password");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Connect again" }).click();
  await dialog.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.locator(".card .message")).toBeVisible();
  await page.getByRole("button", { name: "Connect again" }).click();
  await expect(page.locator(".card .message")).toBeVisible();
  await expect(dialog).toHaveCount(0);
});

test("sorting the machines of a shared platform shares nothing, and says nothing of the kind", async ({ page }) => {
  const key = await server(14363, "--plain");
  const id = await api<string>("share.create", { server: "http://127.0.0.1:14363", key, name: "Team", me: "Olga" });
  const platform = await save("nodes", folder("guac", await guacamole("db"), { parent: id }));
  await api("platform.refresh", { id: platform });
  const plain = await save("nodes", { name: "Sub", kind: "folder", parent: id });
  await openApp(page);
  const from = (await row(page, "db").boundingBox())!;
  const to = (await row(page, "Sub").boundingBox())!;
  await page.mouse.move(from.x + 60, from.y + 10);
  await page.mouse.down();
  await page.mouse.move(to.x + 60, to.y + to.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect.poll(async () => (await entry("db")).parent).toBe(plain);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect((await entry("db")).share).toBeNull();
});

test("sharing that has begun cannot be cancelled halfway", async ({ page }) => {
  const key = await server(14364, "--plain");
  // The way to the server is slow.
  let open = false;
  const held: (() => void)[] = [];
  const slow = net.createServer((near) => {
    const go = () => {
      const far = net.connect(14364, "127.0.0.1");
      near.pipe(far).pipe(near);
      far.on("error", () => near.destroy());
      near.on("error", () => far.destroy());
    };
    open ? go() : held.push(go);
  });
  await new Promise<void>((done) => slow.listen(0, "127.0.0.1", done));
  servers.push(slow);
  const address = `http://127.0.0.1:${(slow.address() as net.AddressInfo).port}`;
  const parent = await save("nodes", { kind: "folder", name: "Private" });
  await save("nodes", connection("box", { parent, auth: login() }));
  await openApp(page);
  await pick(page, "Private", "Share this folder");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Your name").fill("Olga");
  await dialog.getByLabel("Address of the server").fill(address);
  await dialog.getByLabel("Key of the server").fill(key);
  await dialog.getByRole("button", { name: "Share", exact: true }).click();
  await expect.poll(() => held.length).toBeGreaterThan(0);
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  open = true;
  for (const go of held) go();
  await expect(dialog).toHaveCount(0);
  expect((await entry("box")).share).not.toBeNull();
});

test("a Guacamole server can ask for a login, but not for anything else and not forever", async ({ page }) => {
  const size = say("size", "1", "640", "480");
  const ask = say("required", "username", "password", "password");
  const add = async (name: string, tunnel: string) => {
    const id = await save("nodes", folder(`${name} folder`, await guacamole(name, tunnel)));
    await api("platform.refresh", { id });
  };
  await add("asks", size + ask);
  await add("endless", size + ask.repeat(4));
  await add("nosy", size + say("required", "Master password"));
  await openApp(page);

  await row(page, "asks").last().dblclick();
  await expect(page.getByRole("heading", { name: "Sign in to asks" })).toBeVisible();
  await page.getByLabel("User name").fill("olga");
  await page.getByLabel("Password", { exact: true }).fill("secret");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Sign in to asks" })).toHaveCount(0);
  const sent = say("argv", "0", "text/plain", "password").slice(0, -1).split(",").slice(2).join(",");
  await expect.poll(() => heard).toContain(sent);
  await expect.poll(() => heard).toContain(Buffer.from("secret").toString("base64"));

  // The question belongs to its tab, so it is never in front of the lock screen.
  await row(page, "asks").last().dblclick();
  await expect(page.getByRole("heading", { name: "Sign in to asks" })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.screenshot({ path: "test-results/sign-in.png" });
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("heading", { name: "Disconnected" })).toBeVisible();

  await row(page, "endless").last().dblclick();
  const message = page.locator(".pane:not(.hidden) .card .message");
  await expect(message).toHaveText("Guacamole keeps asking for the login.");
  await row(page, "nosy").last().dblclick();
  await expect(message).toHaveText("Guacamole asks for something that Postern cannot send.");
  await expect(page.getByText("Master password")).toHaveCount(0);
});

test("an import cannot claim to be part of a shared vault", async ({ page }) => {
  const path = `${process.cwd()}/target/e2e/import-${Date.now()}.json`;
  const nodes = [{ id: "a", name: "web", kind: "connection", host: "h", share: "nowhere", ownAuth: login() }];
  writeFileSync(path, JSON.stringify({ format: "postern-export", version: 1, document: { nodes } }));
  const { token } = await api("import.read", { path, password: null });
  await api("import.apply", { token, parent: null });
  await openApp(page);
  await pick(page, "web", /^Edit/);
  await expect(page.getByRole("dialog").getByLabel("Host")).toBeEnabled();
  expect(await entry("web")).toMatchObject({ share: null, ownAuth: null });
});
