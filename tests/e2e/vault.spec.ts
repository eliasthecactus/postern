import { api, connection, expect, login, openApp, PASSWORD, row, save, test } from "./util";

test("a new vault is created, locked and opened again", async ({ page }) => {
  await api("vault.lock");
  await page.goto("/");
  await page.getByRole("button", { name: "Create another vault" }).click();
  await page.getByLabel("Name", { exact: true }).fill("Second");
  const create = page.getByRole("button", { name: "Create vault" });
  await page.getByLabel("Master password").fill("short");
  await expect(create).toBeDisabled();
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.getByLabel("Repeat the password").fill(`${PASSWORD}x`);
  await create.click();
  await expect(page.getByText("The two passwords differ.")).toBeVisible();
  await page.getByLabel("Repeat the password").fill(PASSWORD);
  await create.click();
  await page.getByLabel("Path").fill(`${process.cwd()}/target/e2e/second-${Date.now()}.postern`);
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByText("Your vault is empty")).toBeVisible();

  await page.getByRole("button", { name: /^Lock/ }).click();
  await page.getByLabel("Master password").fill("not the password");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(page.getByRole("alert").or(page.locator(".error"))).toContainText(/password/i);
  await page.getByLabel("Master password").fill(PASSWORD);
  await page.keyboard.press("Enter");
  await expect(page.getByText("Your vault is empty")).toBeVisible();
});

test("secrets never reach the page unless they are asked for", async ({ page }) => {
  await save("nodes", connection("web01", { port: 2201, auth: login("demo", "top-secret-value") }));
  const seen: string[] = [];
  page.on("response", async (r) => {
    if (r.url().includes("/rpc/")) seen.push(await r.text().catch(() => ""));
  });
  await openApp(page);
  await row(page, "web01").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit…" }).click();
  await page.getByRole("button", { name: "Login", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "Password" })).toHaveValue("");
  expect(seen.join("")).not.toContain("top-secret-value");
  await page.getByRole("button", { name: "Show" }).click();
  await expect(page.getByRole("textbox", { name: "Password" })).toHaveValue("top-secret-value");
  // Saving without touching the password keeps it.
  await page.getByLabel("User name").fill("other");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  const doc = await api("vault.snapshot");
  const node = doc.nodes[0];
  expect(node.auth.username).toBe("other");
  expect(await api("secret.reveal", { collection: "nodes", id: node.id, path: "auth.password" })).toBe(
    "top-secret-value",
  );
});

test("the lock hides everything and closes dialogs", async ({ page }) => {
  await save("nodes", connection("web01", {}));
  await openApp(page);
  await page.getByRole("button", { name: "New connection" }).first().click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await api("vault.lock");
  await expect(page.getByRole("heading", { name: /^Unlock/ })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText("web01")).toHaveCount(0);
});

test("the master password is changed", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: /^Settings/ }).click();
  await page.getByRole("button", { name: "Security" }).click();
  await page.getByRole("button", { name: "Change the master password…" }).click();
  await page.getByLabel("Current password").fill(PASSWORD);
  await page.getByLabel("New password", { exact: true }).fill("a different long one");
  await page.getByLabel("Repeat the new password").fill("a different long one");
  await page.getByRole("button", { name: "Change it" }).click();
  await expect(page.getByText("The master password was changed.")).toBeVisible();
  await api("vault.lock");
  await expect(api("vault.unlock", { password: PASSWORD })).rejects.toThrow();
  await api("vault.unlock", { password: "a different long one" });
});

test("a changed server key cannot be waved through", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => {
    const prompt = {
      type: "identity",
      scheme: "ssh",
      host: "web01.example.com",
      port: 22,
      algorithm: "ssh-ed25519",
      fingerprint: "SHA256:new",
      detail: "",
      known: ["ssh-ed25519 SHA256:old"],
    };
    (window as any).postern.setStore({ prompts: [{ id: "made-up", session: null, prompt }] });
  });
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("has changed");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.waitForTimeout(700);
  await expect(dialog.getByRole("button", { name: "Just this once" })).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Replace the old one" })).toBeDisabled();
  await dialog.getByLabel("I know why it changed").check();
  await expect(dialog.getByRole("button", { name: "Replace the old one" })).toBeEnabled();
});
