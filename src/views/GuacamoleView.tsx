import Guacamole from "guacamole-common-js";
import { useEffect, useRef } from "react";
import { call } from "../lib/bridge";
import { shortcut } from "../lib/keys";
import { ask, handles, ui, type View } from "../lib/store";
import { APP_KEYS } from "./RdpView";
import { useSession } from "./useSession";

const CONTROL = 0xffe3;
const ALT = 0xffe9;
const DELETE = 0xffff;
const RETURN = 0xff0d;
/** Meta and Super, left and right. */
const COMMAND = [0xffe7, 0xffe8, 0xffeb, 0xffec];

type Client = InstanceType<typeof Guacamole.Client>;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** Draws what a Guacamole server sends. The engine holds the connection and the login. */
export function GuacamoleView({ view }: { view: View }) {
  const box = useRef<HTMLDivElement>(null);
  const client = useRef<Client | null>(null);
  const parser = useRef<InstanceType<typeof Guacamole.Parser> | null>(null);

  const wanted = () => {
    const scale = window.devicePixelRatio || 1;
    const { clientWidth, clientHeight } = box.current!;
    return {
      width: Math.round(clientWidth * scale),
      height: Math.round(clientHeight * scale),
      scale: Math.round(scale * 100),
    };
  };

  const fit = () => {
    const display = client.current?.getDisplay();
    if (!display || !box.current || !display.getWidth()) return;
    const { clientWidth, clientHeight } = box.current;
    const room = Math.min(clientWidth / display.getWidth(), clientHeight / display.getHeight());
    display.scale(Math.min(room, 1));
  };

  const { send, session } = useSession(view, {
    request: () => ({ ...wanted(), timezone: Intl.DateTimeFormat().resolvedOptions().timeZone }),
    onEvent: (event) => {
      if (event.type === "guacamole" && box.current) start(box.current);
    },
    onBytes: (bytes) => {
      const id = session();
      parser.current?.receive(decoder.decode(bytes));
      if (id) void call("session.ack", { id, bytes: bytes.length }).catch(() => {});
    },
  });

  function start(target: HTMLElement) {
    const tunnel = new Guacamole.Tunnel();
    tunnel.connect = () => tunnel.setState(Guacamole.Tunnel.State.OPEN);
    tunnel.disconnect = () => tunnel.setState(Guacamole.Tunnel.State.CLOSED);
    tunnel.sendMessage = (...elements) => send(encoder.encode(Guacamole.Parser.toInstruction(elements)));
    const reader = new Guacamole.Parser();
    reader.oninstruction = (opcode, args) => tunnel.oninstruction?.(opcode, args);
    parser.current = reader;

    const guac = new Guacamole.Client(tunnel);
    client.current = guac;
    const display = guac.getDisplay();
    target.replaceChildren(display.getElement());
    display.onresize = fit;

    const mouse = new Guacamole.Mouse(display.getElement());
    mouse.onEach(["mousedown", "mousemove", "mouseup"], (e) => guac.sendMouseState(e.state, true));
    display.oncursor = (image, x, y) => display.showCursor(!mouse.setCursor(image, x, y));

    guac.onclipboard = (stream, type) => {
      if (!type.startsWith("text/")) return;
      const text = new Guacamole.StringReader(stream);
      let all = "";
      text.ontext = (part) => {
        all += part;
      };
      text.onend = () => void call("clipboard.write", { text: all }).catch(() => {});
    };
    guac.onrequired = async (parameters) => {
      for (const name of parameters) {
        const answer = await ask({
          title: `${view.node.name} asks`,
          message: "Guacamole needs this to sign in to the server.",
          confirm: "Continue",
          input: { label: name, value: "", secret: /pass|key/i.test(name) },
        });
        const writer = new Guacamole.StringWriter(guac.createArgumentValueStream("text/plain", name));
        writer.sendText(answer ?? "");
        writer.sendEnd();
      }
    };
    guac.connect();
    target.focus();
  }

  // biome-ignore lint/correctness/useExhaustiveDependencies: the helpers only read refs
  useEffect(() => {
    const target = box.current!;
    const press = (keysym: number) => {
      client.current?.sendKeyEvent(1, keysym);
      client.current?.sendKeyEvent(0, keysym);
    };
    const translate = (keysym: number) => (ui().commandAsControl && COMMAND.includes(keysym) ? CONTROL : keysym);
    const keyboard = new Guacamole.Keyboard(target);
    keyboard.onkeydown = (keysym) => {
      client.current?.sendKeyEvent(1, translate(keysym));
      return false;
    };
    keyboard.onkeyup = (keysym) => client.current?.sendKeyEvent(0, translate(keysym));
    const release = () => keyboard.reset();
    target.addEventListener("blur", release);

    let timer: ReturnType<typeof setTimeout>;
    const observer = new ResizeObserver(() => {
      fit();
      clearTimeout(timer);
      timer = setTimeout(() => {
        const { width, height } = wanted();
        if (width > 200 && height > 200) client.current?.sendSize(width, height);
      }, 350);
    });
    observer.observe(target);

    handles.set(view.id, {
      focus: () => target.focus(),
      type: (text) => {
        for (const c of text) {
          const code = c.codePointAt(0)!;
          press(c === "\n" ? RETURN : code < 0x100 ? code : 0x01000000 + code);
        }
      },
      keys: () => {
        for (const key of [CONTROL, ALT, DELETE]) client.current?.sendKeyEvent(1, key);
        for (const key of [DELETE, ALT, CONTROL]) client.current?.sendKeyEvent(0, key);
      },
    });
    return () => {
      clearTimeout(timer);
      observer.disconnect();
      target.removeEventListener("blur", release);
      handles.delete(view.id);
      client.current = null;
      parser.current = null;
    };
  }, [view.id]);

  return (
    <div
      ref={box}
      className="screen guacamole"
      tabIndex={0}
      role="application"
      aria-label={`Screen of ${view.node.name}`}
      onPointerDown={(e) => e.currentTarget.focus()}
      onKeyDownCapture={(e) => {
        const key = shortcut(e.nativeEvent);
        if (!key || !APP_KEYS.has(key)) return;
        e.stopPropagation();
        window.dispatchEvent(new KeyboardEvent("keydown", e.nativeEvent));
      }}
      onFocus={() => {
        void call<string>("clipboard.read", { share: true })
          .then((text) => {
            if (!text || !client.current) return;
            const writer = new Guacamole.StringWriter(client.current.createClipboardStream("text/plain"));
            writer.sendText(text);
            writer.sendEnd();
          })
          .catch(() => {});
      }}
    />
  );
}
