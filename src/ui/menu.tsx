import type { ReactNode } from "react";
import { useEffect, useLayoutEffect, useRef } from "react";
import { create } from "zustand";

export type MenuItem =
  | { label: string; icon?: ReactNode; hint?: string; danger?: boolean; disabled?: boolean; run: () => void }
  | null
  | false;

const useMenu = create<{ items: MenuItem[]; x: number; y: number } | { items: null }>(() => ({ items: null }));

/** `null` draws a separator, `false` leaves an entry out. */
export function openMenu(at: { clientX: number; clientY: number; preventDefault: () => void }, items: MenuItem[]) {
  at.preventDefault();
  useMenu.setState({ items: items.filter((i) => i !== false), x: at.clientX, y: at.clientY }, true);
}
const closeMenu = () => useMenu.setState({ items: null }, true);

export function MenuHost() {
  const menu = useMenu();
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const box = ref.current;
    if (!box || !menu.items) return;
    const { width, height } = box.getBoundingClientRect();
    box.style.left = `${Math.max(6, Math.min(menu.x, innerWidth - width - 6))}px`;
    box.style.top = `${Math.max(6, Math.min(menu.y, innerHeight - height - 6))}px`;
    box.focus();
  }, [menu]);
  useEffect(() => {
    if (!menu.items) return;
    const outside = (e: Event) => {
      if (!ref.current?.contains(e.target as globalThis.Node)) closeMenu();
    };
    addEventListener("pointerdown", outside, true);
    addEventListener("blur", closeMenu);
    addEventListener("resize", closeMenu);
    return () => {
      removeEventListener("pointerdown", outside, true);
      removeEventListener("blur", closeMenu);
      removeEventListener("resize", closeMenu);
    };
  }, [menu]);
  if (!menu.items) return null;
  const move = (step: number) => {
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    buttons.at((at < 0 && step < 0 ? 0 : at + step) % buttons.length)?.focus();
  };
  return (
    <div
      ref={ref}
      className="menu"
      role="menu"
      tabIndex={-1}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Escape" || e.key === "Tab") closeMenu();
        else if (e.key === "ArrowDown") move(1);
        else if (e.key === "ArrowUp") move(-1);
        else return;
        e.preventDefault();
      }}
    >
      {menu.items.map((item, i) =>
        item ? (
          <button
            key={i}
            type="button"
            role="menuitem"
            className={item.danger ? "danger" : ""}
            disabled={item.disabled}
            onClick={() => {
              closeMenu();
              item.run();
            }}
          >
            {item.icon}
            {item.label}
            {item.hint && <span className="key">{item.hint}</span>}
          </button>
        ) : (
          <hr key={i} />
        ),
      )}
    </div>
  );
}
