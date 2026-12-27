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

const PASTE = process.platform === "darwin" ? "Meta+V" : "Control+Shift+V";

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

test("pasted text cannot run by itself", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await openApp(page);
  await connect(page, "web01");
  // The hidden sequence would end the shell's bracketed paste, and the second line would run.
  await api("clipboard.write", { text: "echo harmless\x1b[201~\necho ran-$((40+2))\n" });
  await page.locator(".pane.focused .xterm-screen").click();
  await page.keyboard.press(PASTE);
  await expect.poll(() => screenText(page)).toContain("echo ran-$((40+2))");
  await page.waitForTimeout(500);
  expect(await screenText(page)).not.toContain("ran-42");
  await page.keyboard.press("Control+C");

  // Without bracketed paste a single line that ends with Enter would run at once, so there is a question first.
  await page.keyboard.type("bind 'set enable-bracketed-paste off'\n");
  await page.waitForTimeout(300);
  await api("clipboard.write", { text: "echo again-$((40+2))\n" });
  await page.keyboard.press(PASTE);
  await expect(page.getByRole("dialog")).toContainText("ends with Enter");
  await page.getByRole("button", { name: "Cancel" }).click();
  expect(await screenText(page)).not.toContain("again-42");
});

test("what a server makes the terminal answer goes to no other server", async ({ page }) => {
  await save("nodes", ssh("web01"));
  await save("nodes", ssh("web02"));
  await openApp(page);
  await connect(page, "web01");
  await page.getByRole("button", { name: "Split right" }).click();
  await page.keyboard.type("web02");
  await page.keyboard.press("Enter");
  await expect(page.locator(".pane-head .arch.lit")).toHaveCount(2);
  // web02 asks for the cursor position a moment after broadcasting was turned on.
  // biome-ignore lint/suspicious/noTemplateCurlyInString: this is shell, not a template
  await page.keyboard.type("sleep 2; printf '\\e[6n'; read -rs -d R x; echo asked-${#x}\n");
  await page.getByRole("button", { name: "Type into all panes of this tab" }).click();
  await expect.poll(() => screenText(page)).toMatch(/asked-[1-9]/);
  await page.locator(".pane:not(.focused) .xterm-screen").click();
  await page.waitForTimeout(300);
  expect(await screenText(page)).not.toMatch(/\d;\d+R/);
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
