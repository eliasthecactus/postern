import type { PointerEvent as ReactPointerEvent } from "react";

type Drag = {
  label: string;
  onMove: (x: number, y: number) => void;
  onDrop: () => void;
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
  // Keeps the remote desktops below from following the pointer, and the end of the drag from being a click.
  const shield = document.createElement("div");
  shield.className = "drag-shield";
  const move = (m: PointerEvent) => {
    if (!ghost) {
      if (Math.hypot(m.clientX - clientX, m.clientY - clientY) < 5) return;
      ghost = document.createElement("div");
      ghost.className = "drag-ghost";
      ghost.textContent = label;
      document.body.append(shield, ghost);
    }
    ghost.style.left = `${m.clientX + 12}px`;
    ghost.style.top = `${m.clientY + 8}px`;
    onMove(m.clientX, m.clientY);
  };
  const stop = (drop: boolean) => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", up);
    removeEventListener("pointercancel", cancel);
    removeEventListener("keydown", onEscape, true);
    if (ghost && drop) onDrop();
    ghost?.remove();
    shield.remove();
    if (ghost) onEnd();
  };
  const up = () => stop(true);
  const cancel = () => stop(false);
  const onEscape = (k: KeyboardEvent) => k.key === "Escape" && stop(false);
  addEventListener("pointermove", move);
  addEventListener("pointerup", up);
  addEventListener("pointercancel", cancel);
  addEventListener("keydown", onEscape, true);
}

/** The nearest element below the pointer that carries the given data attribute. */
export function under(x: number, y: number, attribute: string): HTMLElement | null {
  const top = document.elementsFromPoint(x, y).find((e) => e.className !== "drag-shield");
  return top?.closest<HTMLElement>(`[data-${attribute}]`) ?? null;
}
