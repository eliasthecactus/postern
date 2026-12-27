// Runs inside the window of a development build. It uses the app the way a person would and writes down what it saw.
(async () => {
  const log = [];
  const rpc = (method, params = {}) => window.__TAURI_INTERNALS__.invoke("rpc", { method, params });
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const until = async (what, find, ms = 20000) => {
    for (const start = Date.now(); Date.now() - start < ms; await wait(50)) {
      const found = find();
      if (found) {
        log.push(`ok: ${what}`);
        return found;
      }
    }
    throw new Error(`never saw ${what}`);
  };
  const type = (input, value) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const button = (text) => [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === text && !b.disabled);
  const row = (name) => [...document.querySelectorAll("[role=treeitem]")].find((r) => r.textContent.startsWith(name));
  const connect = async (name) => {
    const target = await until(`${name} in the tree`, () => row(name));
    target.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await until(`${name} connected`, () => {
      (button("Trust and connect") ?? button("Run it"))?.click();
      const pane = document.querySelector(`.pane:not(.hidden)[aria-label="${name}"]`);
      return pane && !pane.querySelector(".overlay") && document.querySelector(".statusbar .lamp.connected");
    });
    await wait(1500);
  };
  addEventListener("error", (e) => log.push(`problem: ${e.message}`));
  addEventListener("unhandledrejection", (e) => log.push(`problem: ${e.reason?.message ?? JSON.stringify(e.reason)}`));
  document.addEventListener("securitypolicyviolation", (e) => log.push(`problem: blocked ${e.violatedDirective} ${e.blockedURI}`));

  const { logDir, shell, testbed } = window.SMOKE;
  try {
    log.push(navigator.userAgent);
    const fields = await until("the first-start screen", () => {
      const all = document.querySelectorAll("input[type=password]");
      return all.length === 2 && all;
    });
    for (const field of fields) type(field, "correct horse battery");
    (await until("the create button", () => button("Create vault"))).click();
    await until("the start page", () => document.querySelector(".quick"));
    await rpc("settings.set", { patch: { logDir, ui: { theme: "dark" } } });

    const save = (item) => rpc("item.save", { collection: "nodes", item: { kind: "connection", ...item } });
    await save({ name: "shell", protocol: "local", order: 1, auth: { mode: "none" }, local: { shell }, terminal: { logSession: true } });
    await connect("shell");
    document.querySelector(".pane:not(.hidden) textarea").focus();
    document.execCommand("insertText", false, "echo smoke-test");
    document.querySelector(".pane:not(.hidden) textarea")
      .dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
    await wait(1500);

    if (testbed) {
      const login = { mode: "inline", username: "demo", password: { $secret: "demo-pass" } };
      await save({ name: "server", host: "127.0.0.1", port: 2201, order: 2, auth: login });
      await save({ name: "desktop", protocol: "rdp", host: "127.0.0.1", port: 3389, order: 3, auth: login, rdp: { nla: false, clipboard: false } });
      await save({ name: "screen", protocol: "vnc", host: "127.0.0.1", port: 5901, order: 4, auth: { mode: "inline", password: { $secret: "demo-vnc" } } });
      await connect("server");
      for (const name of ["desktop", "screen"]) {
        await connect(name);
        await wait(3000);
        const canvas = document.querySelector(".pane:not(.hidden) .screen canvas");
        const { data } = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height);
        let lit = 0;
        for (let i = 0; i < data.length; i += 4) if (data[i] || data[i + 1] || data[i + 2]) lit++;
        log.push(`${lit > 100_000 ? "ok" : "problem"}: ${name} shows ${canvas.width} x ${canvas.height}, ${lit} pixels lit`);
      }
    }

    // A terminal that comes back to the front must have a canvas of the right size.
    row("shell").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await wait(1500);
    document.querySelectorAll("[role=tab]")[0].click();
    await wait(800);
    const [canvas] = [...document.querySelectorAll(".pane:not(.hidden) .xterm-screen canvas:not(.xterm-link-layer)")];
    const scale = canvas ? canvas.width / canvas.clientWidth : 0;
    const right = !canvas || Math.abs(scale - devicePixelRatio) < 0.05;
    log.push(`${right ? "ok" : "problem"}: terminal drawn at scale ${scale.toFixed(2)} on a ${devicePixelRatio} screen`);
    log.push("done");
  } catch (e) {
    log.push(`problem: ${e.message ?? JSON.stringify(e)}`, `page: ${document.body.innerText.slice(0, 400)}`);
  }
  await rpc("settings.set", { patch: { ui: { theme: "dark", report: log } } });
})();
