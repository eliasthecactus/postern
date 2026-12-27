import RFB from "@novnc/novnc";
import { useEffect, useRef } from "react";
import { call } from "../lib/bridge";
import { shortcut } from "../lib/keys";
import { attempt, handles, type View } from "../lib/store";
import { APP_KEYS } from "./RdpView";
import { useSession } from "./useSession";

const CONTROL = 0xffe3;
const C = 0x63;
const V = 0x76;

/** Looks like a data channel to noVNC. The engine has already signed in, so noVNC sees an open server. */
class EngineChannel {
  binaryType = "arraybuffer";
  protocol = "";
  readyState = "open";
  onopen: (() => void) | null = null;
  onclose: ((e: object) => void) | null = null;
  onerror: ((e: object) => void) | null = null;
  onmessage: ((e: { data: ArrayBuffer }) => void) | null = null;
  constructor(public send: (data: Uint8Array<ArrayBuffer>) => void) {}
  close() {
    if (this.readyState === "closed") return;
    this.readyState = "closed";
    this.onclose?.({ code: 1000, reason: "" });
  }
}

export function VncView({ view }: { view: View }) {
  const box = useRef<HTMLDivElement>(null);
  const channel = useRef<EngineChannel | null>(null);
  const rfb = useRef<RFB | null>(null);
  const { viewOnly } = view.node.vnc;

  const { send, session } = useSession(view, {
    request: () => ({}),
    onEvent: (event) => {
      if (event.type === "rfb" && box.current) {
        box.current.replaceChildren();
        channel.current = new EngineChannel((data) => send(new Uint8Array(data)));
        const { viewOnly, shared, quality } = view.node.vnc;
        const client = new RFB(box.current, channel.current, { shared });
        client.viewOnly = viewOnly;
        client.scaleViewport = true;
        client.resizeSession = !viewOnly;
        client.background = "transparent";
        client.qualityLevel = quality ?? 7;
        client.addEventListener("clipboard", (e) => {
          if (!viewOnly) void call("clipboard.write", { text: (e as CustomEvent).detail.text }).catch(() => {});
        });
        client.addEventListener("connect", () => client.focus());
        rfb.current = client;
      }
      if (event.type === "status" && (event.state === "closed" || event.state === "failed")) channel.current?.close();
    },
    onBytes: (bytes) => {
      const id = session();
      channel.current?.onmessage?.({
        data: bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer,
      });
      if (id) void call("session.ack", { id, bytes: bytes.length }).catch(() => {});
    },
  });

  useEffect(() => {
    const type = (text: string) => {
      for (const c of text) {
        const code = c.codePointAt(0)!;
        // X11 keysyms: Latin-1 as it is, everything else in the Unicode range.
        rfb.current?.sendKey(c === "\n" ? 0xff0d : code < 0x100 ? code : 0x01000000 + code, null);
      }
    };
    const chord = (keysym: number) => {
      rfb.current?.sendKey(CONTROL, "ControlLeft", true);
      rfb.current?.sendKey(keysym, null);
      rfb.current?.sendKey(CONTROL, "ControlLeft", false);
      rfb.current?.focus();
    };
    handles.set(view.id, {
      focus: () => rfb.current?.focus(),
      type,
      keys: () => rfb.current?.sendCtrlAltDel(),
      ...(!viewOnly && {
        copy: () => chord(C),
        paste: async () => {
          const text = await attempt(() => call<string>("clipboard.read"));
          if (text) rfb.current?.clipboardPasteFrom(text);
          chord(V);
        },
      }),
    });
    return () => {
      handles.delete(view.id);
      channel.current?.close();
      rfb.current = null;
    };
  }, [view.id, viewOnly]);

  return (
    <div
      className="screen"
      // App shortcuts are taken before noVNC sees the key.
      onKeyDownCapture={(e) => {
        const key = shortcut(e.nativeEvent);
        if (!key || !APP_KEYS.has(key)) return;
        e.stopPropagation();
        window.dispatchEvent(new KeyboardEvent("keydown", e.nativeEvent));
      }}
      onFocusCapture={() => {
        if (view.node.vnc.viewOnly) return;
        void call<string>("clipboard.read", { share: true })
          .then((text) => text && rfb.current?.clipboardPasteFrom(text))
          .catch(() => {});
      }}
    >
      <div ref={box} className="vnc" />
    </div>
  );
}
