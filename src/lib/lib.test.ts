import { describe, expect, test } from "vitest";
import { scancode, shortcut } from "./keys";
import { dividers, type Layout, rects, resize, sideAt, split, viewsIn, without } from "./layout";
import { inheritedFrom, newNode } from "./model";
import { parseQuick } from "./quick";
import { orderAt, pathOf, visibleRows } from "./tree";
import type { Doc, Node } from "./types";

const node = (id: string, parent: string | null, more: Partial<Node> = {}): Node => ({
  ...newNode(more.kind ?? "connection", parent),
  id,
  name: id,
  ...more,
});
const nodes = [
  node("site", null, { kind: "folder", order: 1, auth: { mode: "prompt", username: "root" } }),
  node("rack", "site", { kind: "folder", order: 1 }),
  node("web", "rack", { host: "10.0.0.5", order: 2, tags: ["prod"] }),
  node("db", "rack", { host: "10.0.0.6", order: 1 }),
  node("lost", "gone", { order: 9 }),
];

describe("tree", () => {
  test("shows children in order and hides collapsed folders", () => {
    expect(visibleRows(nodes, new Set()).map((r) => [r.node.id, r.depth])).toEqual([
      ["site", 0],
      ["rack", 1],
      ["db", 2],
      ["web", 2],
      ["lost", 0],
    ]);
    expect(visibleRows(nodes, new Set(["rack"])).map((r) => r.node.id)).toEqual(["site", "rack", "lost"]);
  });
  test("what lost its folder in a shared vault stays in there", () => {
    const team = [
      node("team", null, { kind: "folder", share: "team" }),
      node("lost", "gone", { share: "team" }),
      node("mine", "gone"),
    ];
    expect(visibleRows(team, new Set()).map((r) => [r.node.id, r.depth])).toEqual([
      ["mine", 0],
      ["team", 0],
      ["lost", 1],
    ]);
  });
  test("search opens the folders around a hit", () => {
    expect(visibleRows(nodes, new Set(["site"]), "rack PROD").map((r) => r.node.id)).toEqual(["site", "rack", "web"]);
    expect(visibleRows(nodes, new Set(), "nothing")).toEqual([]);
  });
  test("dropping lands between siblings", () => {
    const none = new Set<string>();
    expect(orderAt(nodes, "rack", "web", false, none)).toBe(1.5);
    expect(orderAt(nodes, "rack", "db", false, none)).toBe(0);
    expect(orderAt(nodes, "rack", null, true, none)).toBe(3);
    expect(orderAt(nodes, "rack", "web", false, new Set(["db"]))).toBe(1);
  });
  test("finds the path and the source of inherited settings", () => {
    expect(pathOf(nodes, nodes[2])).toEqual(["site", "rack"]);
    const doc = { nodes } as unknown as Doc;
    expect(inheritedFrom(doc, nodes[2], "auth")?.id).toBe("site");
    expect(inheritedFrom(doc, nodes[2], "via")).toBeNull();
  });
});

describe("layout", () => {
  const two = split({ view: "a" }, "a", "right", { view: "b" });
  test("splits, measures and closes", () => {
    const three = split(two, "b", "top", { view: "c" });
    expect(viewsIn(three)).toEqual(["a", "c", "b"]);
    expect(rects(three).get("b")).toEqual({ x: 0.5, y: 0.5, w: 0.5, h: 0.5 });
    expect(dividers(three).map((d) => [d.path, d.dir, d.at])).toEqual([
      ["", "row", 0.5],
      ["b", "column", 0.5],
    ]);
    expect(without(three, "c")).toEqual(two);
    expect(without({ view: "a" }, "a")).toBeNull();
  });
  test("dividers stay within reach", () => {
    expect((resize(two, "", 0.01) as Extract<Layout, { dir: string }>).ratio).toBe(0.1);
  });
  test("the nearest edge wins", () => {
    expect(sideAt(5, 50, 200, 100)).toBe("left");
    expect(sideAt(100, 95, 200, 100)).toBe("bottom");
  });
});

describe("quick connect", () => {
  const brief = (text: string) => {
    const n = parseQuick(text);
    return n && [n.protocol, n.auth.mode === "prompt" ? n.auth.username : "", n.host, n.port];
  };
  test("reads addresses", () => {
    expect(brief("root@10.0.0.1")).toEqual(["ssh", "root", "10.0.0.1", null]);
    expect(brief("ssh root@web:2222")).toEqual(["ssh", "root", "web", 2222]);
    expect(brief("rdp://CORP\\bob@srv01/")).toEqual(["rdp", "CORP\\bob", "srv01", null]);
    expect(brief("[fe80::1]:22")).toEqual(["ssh", "", "fe80::1", null]);
    expect(brief("2001:db8::7")).toEqual(["ssh", "", "2001:db8::7", null]);
    expect(parseQuick("https://nas.local/login")?.web.url).toBe("https://nas.local/login");
  });
  test("leaves searches and nonsense alone", () => {
    for (const text of ["", "web", "web server", "file:///etc/passwd", "host:99999", "javascript://x"]) {
      expect(parseQuick(text), text).toBeNull();
    }
  });
});

describe("keys", () => {
  test("maps physical keys", () => {
    expect(scancode("KeyA")).toBe(0x1e);
    expect(scancode("ArrowUp")).toBe(0xe048);
    expect(scancode("MetaLeft")).toBe(0xe05b);
    expect(scancode("MetaLeft", true)).toBe(0x1d);
    expect(scancode("Unidentified")).toBeNull();
  });
  test("plain control keys stay with the shell", () => {
    const press = (more: object) => ({
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
      code: "KeyK",
      ...more,
    });
    expect(shortcut(press({ ctrlKey: true }), false)).toBeNull();
    expect(shortcut(press({ ctrlKey: true, shiftKey: true }), false)).toBe("k");
    expect(shortcut(press({ metaKey: true }), true)).toBe("k");
    expect(shortcut(press({ metaKey: true, shiftKey: true }), true)).toBe("shift+k");
    expect(shortcut(press({ ctrlKey: true }), true)).toBeNull();
  });
});
