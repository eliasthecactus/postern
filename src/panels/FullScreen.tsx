import { Minimize } from "lucide-react";
import { useEffect, useState } from "react";
import { isMac, keyHint } from "../lib/keys";
import { onFullscreen, setFullscreen } from "../lib/platform";
import { focusedView, getStore, handles, setStore, toast, useStore } from "../lib/store";
import { Button } from "../ui/kit";

const KEY = keyHint(isMac ? "↩" : "Enter");

/** Shows one session and nothing else, on the whole screen. */
export function toggleFullscreen(on = !getStore().fullscreen) {
  const view = focusedView();
  if (on === getStore().fullscreen || (on && !view)) return;
  setStore({ fullscreen: on });
  void setFullscreen(on).catch(() => {});
  // Nothing on the screen says how to get back, and the session may want every other key for itself.
  const alone = getStore().broadcast ? " Until then, your keys go to this session only." : "";
  if (on) toast(`${KEY} or the top edge of the screen brings you back.${alone}`);
  requestAnimationFrame(() => handles.get(view?.id ?? "")?.focus());
}

/** The way back, for a pointer at the top edge. */
export function FullScreen() {
  const on = useStore((s) => s.fullscreen);
  const view = useStore((s) => {
    const tab = s.tabs.find((t) => t.id === s.active);
    return tab && !s.section ? s.views[tab.focus] : undefined;
  });
  const [near, setNear] = useState(false);

  useEffect(() => {
    if (!on) return;
    setNear(false);
    const move = (e: PointerEvent) => setNear((was) => e.clientY <= (was ? 110 : 2));
    // Views of remote screens keep pointer events for themselves.
    addEventListener("pointermove", move, { capture: true });
    const stop = onFullscreen((full) => {
      if (!full) setStore({ fullscreen: false });
    });
    return () => {
      removeEventListener("pointermove", move, { capture: true });
      stop();
    };
  }, [on]);

  // The session was closed, or something else is shown now.
  useEffect(() => {
    if (on && !view) toggleFullscreen(false);
  }, [on, view]);

  if (!on || !view || !near) return null;
  return (
    <div className="fullscreen-bar">
      <span className="ellipsis">{view.node.name}</span>
      <Button onClick={() => toggleFullscreen(false)}>
        <Minimize size={13} />
        Leave full screen
      </Button>
    </div>
  );
}
