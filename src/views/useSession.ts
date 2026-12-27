import { useCallback, useEffect, useRef } from "react";
import { errorOf, openSession, type SessionLink } from "../lib/bridge";
import { getStore, patchView, reconnect, toast, ui, type View, WAITING } from "../lib/store";
import type { OpenRequest, SessionEvent } from "../lib/types";

type Handlers = {
  request: () => Partial<OpenRequest>;
  onBytes?: (bytes: Uint8Array<ArrayBuffer>) => void;
  onEvent?: (event: SessionEvent) => void;
};

const RETRY_SECONDS = [1, 2, 5, 10, 20];
/** Automatic attempts since the last time a view was connected. */
const retries = new Map<string, number>();

/** Keeps one engine session per view and attempt, and mirrors its state into the store. */
export function useSession(view: View, handlers: Handlers) {
  const link = useRef<SessionLink | null>(null);
  const latest = useRef(handlers);
  latest.current = handlers;
  const { id, attempt } = view;

  // biome-ignore lint/correctness/useExhaustiveDependencies: a new attempt is what opens a new session
  useEffect(() => {
    let alive = true;
    let wasConnected = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const current = getStore().views[id];
    if (!current) return;
    const onEvent = (event: SessionEvent) => {
      if (!alive) return;
      if (event.type === "status") {
        const { state, message = "", code = "" } = event;
        if (state === "connected") {
          wasConnected = true;
          retries.delete(id);
          patchView(id, {
            state,
            message: "",
            code: "",
            username: event.username ?? "",
            password: event.password ?? false,
            copied: null,
            since: Date.now() / 1000,
          });
        } else if (state === "connecting") {
          patchView(id, { state, message });
        } else {
          patchView(id, { state, message, code, session: null, recording: false, copied: null });
          if (code === "locked") return patchView(id, { message: WAITING });
          const tried = retries.get(id) ?? 0;
          // Only a lost connection is retried. A refused login repeated by a machine locks accounts.
          if (
            state === "failed" &&
            code === "network" &&
            (wasConnected || tried > 0) &&
            ui().autoReconnect &&
            tried < RETRY_SECONDS.length
          ) {
            retries.set(id, tried + 1);
            patchView(id, { message: `${message} Trying again in ${RETRY_SECONDS[tried]} s.` });
            timer = setTimeout(() => reconnect(id), RETRY_SECONDS[tried] * 1000);
          }
        }
      } else if (event.type === "notice") toast(event.message);
      else if (event.type === "recording") patchView(id, { recording: event.on });
      else if (event.type === "copied")
        patchView(id, { copied: event.names.length ? { names: event.names, bytes: event.bytes } : null });
      else if (event.type === "forward") {
        const forwards = {
          ...getStore().views[id]?.forwards,
          [event.id]: { state: event.state, port: event.port, message: event.message },
        };
        patchView(id, { forwards });
      }
      latest.current.onEvent?.(event);
    };
    const target = current.nodeId ? { nodeId: current.nodeId, ...current.as } : { node: current.node };
    openSession(
      { ...target, ...latest.current.request() },
      {
        onEvent,
        onBytes: (bytes) => alive && latest.current.onBytes?.(bytes),
      },
    ).then(
      (opened) => {
        if (!alive) return opened.close();
        link.current = opened;
        patchView(id, { session: opened.id });
      },
      (e) => {
        const { code, message } = errorOf(e);
        if (alive) patchView(id, { state: "failed", code, message: code === "locked" ? WAITING : message });
      },
    );
    return () => {
      alive = false;
      clearTimeout(timer);
      link.current?.close();
      link.current = null;
    };
  }, [id, attempt]);

  const send = useCallback((bytes: Uint8Array<ArrayBuffer>) => link.current?.send(bytes), []);
  const session = useCallback(() => link.current?.id ?? null, []);
  /** Ends the session from this side. */
  const end = useCallback(
    (state: "closed" | "failed", message = "") => {
      link.current?.close();
      patchView(id, { state, message, code: "", session: null });
    },
    [id],
  );
  return { send, session, end };
}
