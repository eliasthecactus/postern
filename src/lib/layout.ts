/** How the panes of one tab share the space. Leaves name a view, splits hold two halves. */
export type Layout = { view: string } | { dir: "row" | "column"; ratio: number; a: Layout; b: Layout };
export type Rect = { x: number; y: number; w: number; h: number };
export type Side = "left" | "right" | "top" | "bottom";
export type Divider = { path: string; dir: "row" | "column"; rect: Rect; at: number };

const WHOLE: Rect = { x: 0, y: 0, w: 1, h: 1 };

export const viewsIn = (layout: Layout): string[] =>
  "view" in layout ? [layout.view] : [...viewsIn(layout.a), ...viewsIn(layout.b)];

export function split(layout: Layout, target: string, side: Side, added: Layout): Layout {
  if ("view" in layout) {
    return layout.view === target ? join(layout, side, added) : layout;
  }
  return { ...layout, a: split(layout.a, target, side, added), b: split(layout.b, target, side, added) };
}

/** Puts something beside a whole layout, whatever is in it. */
export function join(layout: Layout, side: Side, added: Layout): Layout {
  const dir = side === "left" || side === "right" ? "row" : "column";
  const first = side === "left" || side === "top";
  return { dir, ratio: 0.5, a: first ? added : layout, b: first ? layout : added };
}

export const opposite = (side: Side): Side =>
  ({ left: "right", right: "left", top: "bottom", bottom: "top" })[side] as Side;

/** `null` when the last view is gone. */
export function without(layout: Layout, view: string): Layout | null {
  if ("view" in layout) return layout.view === view ? null : layout;
  const a = without(layout.a, view);
  const b = without(layout.b, view);
  return a && b ? { ...layout, a, b } : (a ?? b);
}

function halves(layout: Extract<Layout, { dir: string }>, r: Rect): [Rect, Rect] {
  return layout.dir === "row"
    ? [
        { ...r, w: r.w * layout.ratio },
        { ...r, x: r.x + r.w * layout.ratio, w: r.w * (1 - layout.ratio) },
      ]
    : [
        { ...r, h: r.h * layout.ratio },
        { ...r, y: r.y + r.h * layout.ratio, h: r.h * (1 - layout.ratio) },
      ];
}

/** Every view's place as fractions of the workspace. */
export function rects(layout: Layout, rect: Rect = WHOLE): Map<string, Rect> {
  if ("view" in layout) return new Map([[layout.view, rect]]);
  const [a, b] = halves(layout, rect);
  return new Map([...rects(layout.a, a), ...rects(layout.b, b)]);
}

export function dividers(layout: Layout, rect: Rect = WHOLE, path = ""): Divider[] {
  if ("view" in layout) return [];
  const [a, b] = halves(layout, rect);
  const at = layout.dir === "row" ? b.x : b.y;
  return [
    { path, dir: layout.dir, rect, at },
    ...dividers(layout.a, a, `${path}a`),
    ...dividers(layout.b, b, `${path}b`),
  ];
}

export function resize(layout: Layout, path: string, ratio: number): Layout {
  if ("view" in layout) return layout;
  if (!path) return { ...layout, ratio: Math.min(0.9, Math.max(0.1, ratio)) };
  const side = path[0] as "a" | "b";
  return { ...layout, [side]: resize(layout[side], path.slice(1), ratio) };
}

/** Which edge of a pane a pointer is nearest to. */
export function sideAt(x: number, y: number, w: number, h: number): Side {
  const near: [Side, number][] = [
    ["left", x / w],
    ["right", 1 - x / w],
    ["top", y / h],
    ["bottom", 1 - y / h],
  ];
  return near.reduce((best, next) => (next[1] < best[1] ? next : best))[0];
}
