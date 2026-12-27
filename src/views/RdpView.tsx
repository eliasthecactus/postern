import { ClipboardCopy, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { call } from "../lib/bridge";
import { bytes } from "../lib/format";
import { scancode, shortcut } from "../lib/keys";
import { pickFolder } from "../lib/platform";
import { attempt, handles, patchView, ui, type View } from "../lib/store";
import { Button, IconButton } from "../ui/kit";
import { useSession } from "./useSession";

const FRAME = 1;
const POINTER = 2;
const HEADER = 12;
const SCAN_CONTROL = scancode("ControlLeft");

/** Keys that reach the app instead of the remote desktop. Everything else on the modifier goes through. */
export const APP_KEYS = new Set(["enter", "k", "w", "1", "2", "3", "4", "5", "6", "7", "8", "9"]);

type InputEvent = Record<string, unknown> & { k: string };

/** Files that were copied on the desktop. They are fetched only when someone wants them. */
function CopiedFiles({ view }: { view: View }) {
  const { copied, session } = view;
  if (!copied || !session) return null;
  const { names } = copied;
  const done = () => patchView(view.id, { copied: null });
  const fetch = async (folder: string | null) => {
    if (await attempt(() => call("clipboard.fetch", { id: session, folder }))) done();
  };
  return (
    <div className="find offer" role="status">
      <ClipboardCopy size={14} />
      <span className="ellipsis">
        {names.length === 1 ? names[0] : `${names.length} items`} copied there
        {copied.bytes > 0 && <span className="faint"> · {bytes(copied.bytes)}</span>}
      </span>
      <Button tone="primary" title="Then you can paste it in any program here" onClick={() => void fetch(null)}>
        Copy to this computer
      </Button>
      <Button
        onClick={async () => {
          const folder = await pickFolder("Save the copied files in");
          if (folder) await fetch(folder);
        }}
      >
        Save to…
      </Button>
      <IconButton label="Not now" small onClick={done}>
        <X size={14} />
      </IconButton>
    </div>
  );
}

export function RdpView({ view }: { view: View }) {
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const queue = useRef<InputEvent[]>([]);
  const dynamic = view.node.rdp.dynamicSize;

  const wanted = () => {
    const scale = window.devicePixelRatio || 1;
    const { clientWidth, clientHeight } = box.current!;
    return {
      width: Math.round(clientWidth * scale),
      height: Math.round(clientHeight * scale),
      scale: Math.round(scale * 100),
    };
  };

  const { session } = useSession(view, {
    request: wanted,
    onEvent: (event) => {
      const target = canvas.current;
      if (!target) return;
      if (event.type === "size" && (target.width !== event.width || target.height !== event.height)) {
        target.width = event.width;
        target.height = event.height;
        fit();
      }
      if (event.type === "pointer") target.style.cursor = event.style;
      if (event.type === "status" && event.state === "connected") {
        target.focus();
        push({ k: "clipboard" });
      }
    },
    onBytes: (bytes) => {
      const id = session();
      draw(bytes);
      if (id) void call("session.ack", { id, bytes: bytes.length }).catch(() => {});
    },
  });

  function draw(bytes: Uint8Array<ArrayBuffer>) {
    const target = canvas.current;
    if (!target || bytes.length < HEADER) return;
    const head = new DataView(bytes.buffer, bytes.byteOffset, HEADER);
    const [x, y, w, h] = [2, 4, 6, 8].map((at) => head.getUint16(at, true));
    if (!w || !h || bytes.length < HEADER + w * h * 4) return;
    const image = new ImageData(new Uint8ClampedArray(bytes.buffer, bytes.byteOffset + HEADER, w * h * 4), w, h);
    if (bytes[0] === FRAME) target.getContext("2d", { alpha: false })?.putImageData(image, x, y);
    if (bytes[0] === POINTER) {
      const small = document.createElement("canvas");
      const ratio = target.clientWidth ? target.width / target.clientWidth : 1;
      small.width = Math.max(1, Math.round(w / ratio));
      small.height = Math.max(1, Math.round(h / ratio));
      const full = new OffscreenCanvas(w, h);
      full.getContext("2d")?.putImageData(image, 0, 0);
      small.getContext("2d")?.drawImage(full, 0, 0, small.width, small.height);
      target.style.cursor = `url(${small.toDataURL()}) ${Math.round(x / ratio)} ${Math.round(y / ratio)}, default`;
    }
  }

  /** One to one when the desktop follows the window, otherwise as large as fits. */
  function fit() {
    const target = canvas.current;
    const outer = box.current;
    if (!target || !outer) return;
    const scale = window.devicePixelRatio || 1;
    const room = Math.min(outer.clientWidth / target.width, outer.clientHeight / target.height);
    const factor = Math.min(room, dynamic ? 1 / scale : Number.POSITIVE_INFINITY);
    target.style.width = `${target.width * factor}px`;
    target.style.height = `${target.height * factor}px`;
  }

  /** Collects the input of one frame, so a fast mouse does not flood the engine. */
  function push(event: InputEvent) {
    const pending = queue.current;
    if (event.k === "move" && pending.at(-1)?.k === "move") pending[pending.length - 1] = event;
    else pending.push(event);
    if (pending.length === 1) requestAnimationFrame(flush);
  }
  function flush() {
    const id = session();
    const events = queue.current.splice(0);
    if (id && events.length) void call("session.input", { id, events }).catch(() => {});
  }

  // biome-ignore lint/correctness/useExhaustiveDependencies: the helpers only read refs
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    const observer = new ResizeObserver(() => {
      fit();
      clearTimeout(timer);
      if (!dynamic) return;
      timer = setTimeout(() => {
        const { width, height, scale } = wanted();
        if (width > 200 && height > 200) push({ k: "resize", w: width, h: height, scale });
      }, 350);
    });
    observer.observe(box.current!);
    const chord = (code: string) => {
      for (const d of [true, false]) {
        const both = [SCAN_CONTROL, scancode(code)];
        for (const c of d ? both : both.toReversed()) push({ k: "key", c, d });
      }
      canvas.current?.focus();
    };
    handles.set(view.id, {
      focus: () => canvas.current?.focus(),
      copy: () => chord("KeyC"),
      paste: () => {
        // What is on the clipboard has to be known there before the desktop looks for it.
        push({ k: "clipboard" });
        chord("KeyV");
      },
      type: (text) => {
        for (const c of text) push(c === "\n" ? { k: "key", c: 0x1c, d: true } : { k: "char", c });
        if (text.includes("\n")) push({ k: "release" });
      },
      keys: (codes) => {
        for (const code of codes) push({ k: "key", c: scancode(code), d: true });
        for (const code of codes.toReversed()) push({ k: "key", c: scancode(code), d: false });
      },
    });
    return () => {
      clearTimeout(timer);
      observer.disconnect();
      handles.delete(view.id);
    };
  }, [view.id, dynamic]);

  const point = (e: React.MouseEvent) => {
    const target = canvas.current!;
    const area = target.getBoundingClientRect();
    const clamp = (value: number, max: number) => Math.max(0, Math.min(max - 1, Math.round(value)));
    return {
      x: clamp(((e.clientX - area.left) * target.width) / area.width, target.width),
      y: clamp(((e.clientY - area.top) * target.height) / area.height, target.height),
    };
  };
  const key = (e: React.KeyboardEvent, down: boolean) => {
    const app = shortcut(e.nativeEvent);
    if (app && APP_KEYS.has(app)) {
      push({ k: "release" });
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.nativeEvent.isComposing) return;
    const code = scancode(e.code, ui().commandAsControl && !e.ctrlKey);
    if (code !== null) push({ k: "key", c: code, d: down });
    else if (down && [...e.key].length === 1) push({ k: "char", c: e.key });
    // macOS sends no key-up for keys released while Cmd is held.
    if (!down && e.key === "Meta") push({ k: "release" });
  };

  return (
    <div ref={box} className="screen">
      <canvas
        ref={canvas}
        tabIndex={0}
        width={16}
        height={16}
        aria-label={`Remote desktop of ${view.node.name}`}
        onKeyDown={(e) => key(e, true)}
        onKeyUp={(e) => key(e, false)}
        onFocus={(e) => {
          const lock = (name: string) => (e.nativeEvent as unknown as KeyboardEvent).getModifierState?.(name) ?? false;
          push({ k: "sync", scroll: false, num: true, caps: lock("CapsLock") });
          push({ k: "clipboard" });
        }}
        onBlur={() => push({ k: "release" })}
        onPointerMove={(e) => push({ k: "move", ...point(e) })}
        onPointerDown={(e) => {
          e.currentTarget.focus();
          e.currentTarget.setPointerCapture(e.pointerId);
          push({ k: "move", ...point(e) });
          push({ k: "button", b: e.button, d: true });
        }}
        onPointerUp={(e) => {
          push({ k: "move", ...point(e) });
          push({ k: "button", b: e.button, d: false });
        }}
        onContextMenu={(e) => e.preventDefault()}
        onWheel={(e) => {
          const clamp = (n: number) => Math.max(-255, Math.min(255, Math.round(n)));
          if (e.deltaY) push({ k: "wheel", v: true, n: clamp(-e.deltaY) });
          if (e.deltaX) push({ k: "wheel", v: false, n: clamp(e.deltaX) });
        }}
      />
      <CopiedFiles view={view} />
    </div>
  );
}
