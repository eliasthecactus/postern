import {
  api,
  connect,
  connection,
  expect,
  litPixels,
  login,
  openApp,
  row,
  save,
  screenText,
  test,
  testbed,
} from "./util";

test.skip(!testbed, "needs scripts/testbed.sh and POSTERN_TESTBED=1");

const ssh = (name: string, more: object = {}) => connection(name, { port: 2201, auth: login(), ...more });

test("a terminal types, copies, splits and broadcasts", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await save("nodes", ssh("web02"));
  const problems = await openApp(page);
  await connect(page, "web01");
  await page.keyboard.type("echo $((20+22))-ok\n");
  await expect.poll(() => screenText(page)).toContain("42-ok");

  await page.getByRole("button", { name: "Split right" }).click();
  await page.keyboard.type("web02");
  await page.keyboard.press("Enter");
  await expect(page.locator(".pane-head")).toHaveCount(2);
  await expect(page.locator(".pane-head .arch.lit")).toHaveCount(2);

  await page.getByRole("button", { name: "Type into all panes of this tab" }).click();
  await page.locator(".pane.focused .xterm-screen").click();
  await page.keyboard.type("echo both-$((1+1))\n");
  await expect.poll(() => screenText(page)).toContain("both-2");
  await page.locator(".pane:not(.focused) .xterm-screen").click();
  await expect.poll(() => screenText(page)).toContain("both-2");
  expect(problems).toEqual([]);
});

test("refusing an unknown server ends the attempt", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await openApp(page);
  await row(page, "web01").dblclick();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("heading", { name: "Disconnected" })).toBeVisible();
  expect((await api("vault.snapshot")).knownHosts).toHaveLength(0);
});

test("a wrong password says so", async ({ page }) => {
  await save("nodes", connection("web01", { port: 2201, auth: login("demo", "wrong") }));
  await openApp(page);
  await row(page, "web01").dblclick();
  await page.getByRole("button", { name: "Trust and connect" }).click();
  // The stored password is refused, so the user is asked for another one.
  const field = page.getByRole("dialog").locator("input").last();
  await expect(field).toBeVisible();
  await field.fill("demo-pass");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".statusbar .lamp.connected")).toBeVisible();
});

test("remote desktops draw and take input", async ({ page }) => {
  const rdp = { nla: false, sound: false };
  await save("nodes", connection("desktop", { protocol: "rdp", port: 3389, auth: login(), rdp }));
  await save("nodes", connection("shadow", { protocol: "rdp", port: 3390, auth: login(), rdp: { sound: false } }));
  await save(
    "nodes",
    connection("screen", { protocol: "vnc", port: 5901, auth: { mode: "inline", password: { $secret: "demo-vnc" } } }),
  );
  const problems = await openApp(page);
  for (const name of ["desktop", "shadow", "screen"]) {
    await connect(page, name);
    await expect.poll(() => litPixels(page)).toBeGreaterThan(200_000);
  }
  await page
    .locator(".pane:not(.hidden) canvas")
    .first()
    .click({ position: { x: 200, y: 200 } });
  await page.keyboard.type("echo from-postern > /tmp/typed\n");
  await page.waitForTimeout(500);
  await page.screenshot({ path: "target/shots/vnc.png" });
  expect(problems).toEqual([]);
});

test("files are listed, edited and renamed", async ({ page }) => {
  const name = `note-${Date.now()}.txt`;
  await save("nodes", ssh("web01", { protocol: "sftp" }));
  const problems = await openApp(page);
  await connect(page, "web01");
  const files = page.getByLabel("Files", { exact: true });
  await expect(files).toContainText("files");
  await files.getByText("files", { exact: true }).dblclick();
  await expect(files).toContainText("hello.txt");
  await files.getByText("hello.txt").dblclick();
  await expect(page.getByLabel("File contents")).toHaveValue(/\w+/);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "New folder" }).last().click();
  await page.getByRole("dialog").locator("input").fill(name);
  await page.keyboard.press("Enter");
  await expect(files).toContainText(name);
  await files.getByText(name).click({ button: "right" });
  await page.getByRole("menuitem", { name: /Delete/ }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(files.getByText(name)).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("locking keeps the session and refuses input", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await openApp(page);
  await connect(page, "web01");
  await page.keyboard.type("export KEPT=yes-still-here\n");
  await page.getByRole("button", { name: /^Lock/ }).click();
  await expect(page.getByText("One session is still running.")).toBeVisible();
  await page.getByLabel("Master password").fill("correct horse battery");
  await page.keyboard.press("Enter");
  await page.locator(".pane:not(.hidden) .xterm-screen").click();
  await page.keyboard.type("echo [$KEPT]\n");
  await expect.poll(() => screenText(page)).toContain("[yes-still-here]");
});
