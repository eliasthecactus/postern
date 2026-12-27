import type { PointerEvent as ReactPointerEvent } from "react";

type Drag = {
  label: string;
  onMove: (x: number, y: number) => void;
  onDrop: (x: number, y: number) => void;
  onEnd: () => void;
};

/**
 * Dragging inside the window with pointer events. The desktop shell needs the native drag and drop for files
 * from outside, and on Windows the two cannot be used together.
 */
export function startDrag(e: ReactPointerEvent, { label, onMove, onDrop, onEnd }: Drag) {
  if (e.button !== 0) return;
  const { clientX, clientY } = e;
  let ghost: HTMLDivElement | null = null;
  const move = (m: PointerEvent) => {
    if (!ghost) {
      if (Math.hypot(m.clientX - clientX, m.clientY - clientY) < 5) return;
      ghost = document.createElement("div");
      ghost.className = "drag-ghost";
      ghost.textContent = label;
      document.body.append(ghost);
    }
    ghost.style.left = `${m.clientX + 12}px`;
    ghost.style.top = `${m.clientY + 8}px`;
    onMove(m.clientX, m.clientY);
  };
  const stop = (drop: PointerEvent | null) => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", up);
    removeEventListener("pointercancel", cancel);
    removeEventListener("keydown", onEscape, true);
    if (ghost && drop) onDrop(drop.clientX, drop.clientY);
    ghost?.remove();
    if (ghost) onEnd();
  };
  const up = (u: PointerEvent) => stop(u);
  const cancel = () => stop(null);
  const onEscape = (k: KeyboardEvent) => k.key === "Escape" && stop(null);
  addEventListener("pointermove", move);
  addEventListener("pointerup", up);
  addEventListener("pointercancel", cancel);
  addEventListener("keydown", onEscape, true);
}

/** The nearest element below the pointer that carries the given data attribute. */
export function under(x: number, y: number, attribute: string): HTMLElement | null {
  return document.elementFromPoint(x, y)?.closest<HTMLElement>(`[data-${attribute}]`) ?? null;
}
