import { expect, test } from "vitest";
import { applied } from "../panels/Bulk";
import { crumbsOf } from "./files";
import type { Layout } from "./layout";
import { newNode } from "./model";
import { asksOf } from "./snippets";
import { nodesIn, paneOf, type View } from "./store";
import type { Node, Pane } from "./types";

const node = (id: string, patch: Partial<Node> = {}): Node => ({
  ...newNode("connection", null),
  id,
  name: id,
  ...patch,
});

test("a snippet asks for each value once, and leaves the shell its own braces", () => {
  expect(asksOf("systemctl restart {ask:Service} && journalctl -u {ask: Service }")).toEqual(["Service"]);
  expect(asksOf("echo {ask:From} {host} {ask:To}")).toEqual(["From", "To"]);
  // biome-ignore lint/suspicious/noTemplateCurlyInString: this is what a shell takes
  expect(asksOf("echo ${ask:x} {a,b} {ask:} ${HOME}")).toEqual([]);
});

test("a path is taken apart on every system", () => {
  expect(crumbsOf("/").map((c) => c.path)).toEqual(["/"]);
  expect(crumbsOf("/srv/www/")).toEqual([
    { name: "/", path: "/" },
    { name: "srv", path: "/srv" },
    { name: "www", path: "/srv/www" },
  ]);
  expect(crumbsOf("C:\\Users\\anna")).toEqual([
    { name: "C:\\", path: "C:\\" },
    { name: "Users", path: "C:\\Users" },
    { name: "anna", path: "C:\\Users\\anna" },
  ]);
  // On a server this is a strange name, but a name.
  expect(crumbsOf("/a\\b").map((c) => c.name)).toEqual(["/", "a\\b"]);
});

test("editing together changes only what was chosen", () => {
  const before = node("web", { host: "10.0.0.1", port: 2222, tags: ["Prod", "old"], notes: "mine" });
  const to = node("", { port: 22, color: "#5fb878", parent: "folder", notes: "other", favorite: true });
  expect(applied(before, new Set(), to, "x", "old")).toEqual(before);
  const after = applied(before, new Set(["port", "addTags", "dropTags"] as const), to, "linux, Prod,", "OLD");
  expect(after).toEqual({ ...before, port: 22, tags: ["Prod", "linux"] });
  const folder = { ...node("f"), kind: "folder" as const };
  const all = applied(folder, new Set(["parent", "color", "port", "favorite", "record"] as const), to, "", "");
  expect(all).toEqual({ ...folder, parent: "folder", color: "#5fb878" });
});

test("a tab is remembered by its connections, and forgets what is not saved", () => {
  const [a, b] = [node("a"), node("b", { protocol: "sftp" })];
  const view = (nodeId: string | null, kind: string, of: Node, as = {}) => ({ nodeId, kind, node: of, as }) as View;
  const views = {
    terminal: view("a", "terminal", a),
    files: view("a", "files", a),
    sftp: view("b", "files", b),
    typed: view(null, "terminal", node("x")),
  };
  const row = (one: string, two: string): Layout => ({ dir: "row", ratio: 0.3, a: { view: one }, b: { view: two } });
  const pane = paneOf(row("terminal", "sftp"), views) as Pane;
  expect(pane).toEqual({ dir: "row", ratio: 0.3, a: { nodeId: "a" }, b: { nodeId: "b" } });
  expect(nodesIn(pane, [a, b]).map((n) => n.id)).toEqual(["a", "b"]);
  expect(nodesIn(pane, [b]).map((n) => n.id)).toEqual(["b"]);
  expect(paneOf(row("typed", "files"), views)).toEqual({ nodeId: "a", view: "sftp" });
  expect(paneOf({ view: "typed" }, views)).toBeNull();
});
