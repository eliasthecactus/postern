// Dragging tabs, panes and connections onto the sessions, to put them side by side.

import { type Side, sideAt, viewsIn } from "../lib/layout";
import {
  activate,
  dock,
  getStore,
  type Moving,
  moveTab,
  open,
  patchTab,
  setStore,
  splitOff,
  undock,
} from "../lib/store";
import type { Node } from "../lib/types";
import { startDrag, under } from "../ui/drag";

/** How long the pointer rests on a tab until that tab opens, so that something can be dropped into it. */
const REST = 600;

export type Dragged = Moving | { node: Node };
type Place = { strip: string | null } | { pane: string; side: Side } | { beside: Side };

const ownPanes = (dragged: Dragged): string[] => {
  if ("node" in dragged) return [];
  if ("view" in dragged) return [dragged.view];
  const tab = getStore().tabs.find((t) => t.id === dragged.tab);
  return tab ? viewsIn(tab.layout) : [];
};

/** The half of an area that something would take. */
function half(area: DOMRect, side: Side): React.CSSProperties {
  const { left, top, width, height } = area;
  const part = {
    left: { width: width / 2 },
    right: { left: left + width / 2, width: width / 2 },
    top: { height: height / 2 },
    bottom: { top: top + height / 2, height: height / 2 },
  }[side];
  return { left, top, width, height, ...part };
}

const sideOf = (area: DOMRect, x: number, y: number) => sideAt(x - area.left, y - area.top, area.width, area.height);

function find(dragged: Dragged, x: number, y: number): { place: Place; box?: React.CSSProperties } | null {
  const tab = under(x, y, "tab");
  if (tab) return { place: { strip: tab.dataset.tab! } };
  if (under(x, y, "tabs")) return { place: { strip: null } };
  const pane = under(x, y, "pane");
  if (!pane) return "node" in dragged && under(x, y, "sessions") ? { place: { strip: null } } : null;
  const id = pane.dataset.pane!;
  if (!ownPanes(dragged).includes(id)) {
    const area = pane.getBoundingClientRect();
    const side = sideOf(area, x, y);
    return { place: { pane: id, side }, box: half(area, side) };
  }
  // A tab over itself moves to that side and makes room for another one. A pane has nowhere to go there.
  const all = "tab" in dragged && under(x, y, "workspace")?.getBoundingClientRect();
  if (!all) return null;
  const side = sideOf(all, x, y);
  return { place: { beside: side }, box: half(all, side) };
}

async function put(dragged: Dragged, place: Place) {
  if ("node" in dragged) {
    const { active } = getStore();
    if ("pane" in place && active) {
      patchTab(active, { focus: place.pane });
      return open(dragged.node, { side: place.side });
    }
    // Some connections open in a program of their own, and then there is no tab to move.
    const before = new Set(getStore().tabs.map((t) => t.id));
    await open(dragged.node);
    const added = getStore().tabs.find((t) => !before.has(t.id));
    if (added) moveTab(added.id, "strip" in place ? place.strip : null);
  } else if ("pane" in place) dock(dragged, place.pane, place.side);
  else if ("beside" in place) {
    if ("tab" in dragged) splitOff(dragged.tab, place.beside);
  } else if ("tab" in dragged) moveTab(dragged.tab, place.strip);
  else undock(dragged.view, place.strip);
}

/** The steps of one drag, to be called while the pointer moves. */
export function sessionDrag(dragged: Dragged) {
  let place: Place | null = null;
  let resting: { tab: string; timer: ReturnType<typeof setTimeout> } | null = null;
  const rest = (tab: string | null) => {
    if (resting?.tab === tab) return;
    clearTimeout(resting?.timer);
    resting = tab === null ? null : { tab, timer: setTimeout(() => activate(tab), REST) };
  };
  return {
    /** Whether this is a place for it. */
    move(x: number, y: number): boolean {
      const found = find(dragged, x, y);
      place = found?.place ?? null;
      const tab = place && "strip" in place ? place.strip : null;
      rest(tab === getStore().active ? null : tab);
      setStore({ drop: found && { tab: tab ?? undefined, box: found.box } });
      return !!found;
    },
    drop() {
      if (place) void put(dragged, place);
    },
    end() {
      rest(null);
      setStore({ drop: null });
    },
  };
}

export function dragSession(e: React.PointerEvent, label: string, moving: Moving) {
  if ((e.target as HTMLElement).closest("button")) return;
  const drag = sessionDrag(moving);
  startDrag(e, { label, onMove: drag.move, onDrop: drag.drop, onEnd: drag.end });
}
