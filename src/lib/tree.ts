import { targetOf } from "./model";
import type { Node } from "./types";

export type Row = { node: Node; depth: number; hasChildren: boolean; open: boolean };

const byOrder = (a: Node, b: Node) => a.order - b.order || a.name.localeCompare(b.name);

export function childrenByParent(nodes: Node[]): Map<string | null, Node[]> {
  const known = new Set(nodes.map((n) => n.id));
  const map = new Map<string | null, Node[]>();
  for (const node of nodes) {
    // An entry whose folder is gone still has to be reachable, and in a shared vault it stays in there.
    const home = node.share !== node.id && node.share && known.has(node.share) ? node.share : null;
    const parent = node.parent && known.has(node.parent) ? node.parent : node.parent && home;
    const list = map.get(parent);
    if (list) list.push(node);
    else map.set(parent, [node]);
  }
  for (const list of map.values()) list.sort(byOrder);
  return map;
}

/** Every word has to appear in the name, target, tags or folder path. */
export function matches(node: Node, path: string, query: string): boolean {
  const text = `${path} ${node.name} ${targetOf(node)} ${node.protocol} ${node.tags.join(" ")}`.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .every((word) => text.includes(word));
}

/** The visible rows, top to bottom. With a query, folders open as far as needed to show the hits. */
export function visibleRows(nodes: Node[], collapsed: ReadonlySet<string>, query = ""): Row[] {
  const children = childrenByParent(nodes);
  const needle = query.trim();
  const walk = (parent: string | null, depth: number, path: string): Row[] =>
    (children.get(parent) ?? []).flatMap((node) => {
      const own = children.get(node.id) ?? [];
      if (!needle) {
        const open = node.kind === "folder" && !collapsed.has(node.id);
        const row = { node, depth, hasChildren: own.length > 0, open };
        return open ? [row, ...walk(node.id, depth + 1, "")] : [row];
      }
      const inside = node.kind === "folder" ? walk(node.id, depth + 1, `${path} ${node.name}`) : [];
      if (!inside.length && !matches(node, path, needle)) return [];
      return [{ node, depth, hasChildren: own.length > 0, open: inside.length > 0 }, ...inside];
    });
  return walk(null, 0, "");
}

export function descendants(nodes: Node[], id: string): Node[] {
  const children = childrenByParent(nodes);
  const walk = (parent: string): Node[] => (children.get(parent) ?? []).flatMap((n) => [n, ...walk(n.id)]);
  return walk(id);
}

export function pathOf(nodes: Node[], node: Node): string[] {
  const path: string[] = [];
  const seen = new Set<string>();
  let parent = node.parent;
  while (parent && !seen.has(parent)) {
    seen.add(parent);
    const folder = nodes.find((n) => n.id === parent);
    if (!folder) break;
    path.unshift(folder.name);
    parent = folder.parent;
  }
  return path;
}

/** A sort key that puts an entry before, after or at the end of its new siblings. */
export function orderAt(
  nodes: Node[],
  parent: string | null,
  target: string | null,
  after: boolean,
  moving: ReadonlySet<string>,
): number {
  const siblings = (childrenByParent(nodes).get(parent) ?? []).filter((n) => !moving.has(n.id));
  if (!siblings.length) return 1;
  const index = siblings.findIndex((n) => n.id === target);
  if (index < 0) return siblings[siblings.length - 1].order + 1;
  const before = after ? siblings[index] : siblings[index - 1];
  const next = after ? siblings[index + 1] : siblings[index];
  if (!before) return next.order - 1;
  if (!next) return before.order + 1;
  return (before.order + next.order) / 2;
}
