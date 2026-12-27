import Guacamole from "guacamole-common-js";
import { useEffect, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { shortcut } from "../lib/keys";
import { attempt, handles, ui, type View } from "../lib/store";
import { Button, SecretField, TextField } from "../ui/kit";
import { APP_KEYS } from "./RdpView";
import { useSession } from "./useSession";

const CONTROL = 0xffe3;
const ALT = 0xffe9;
const DELETE = 0xffff;
const RETURN = 0xff0d;
const C = 0x63;
const V = 0x76;
/** Meta and Super, left and right. */
const COMMAND = [0xffe7, 0xffe8, 0xffeb, 0xffec];

/** What a server may ask for while it signs in. The names are Guacamole's. */
const ASKS: Record<string, string> = { username: "User name", password: "Password", domain: "Domain" };
/** So often a server may ask before we believe that it will never be satisfied. */
const ROUNDS = 3;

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

  /** Puts text onto the clipboard over there. */
  const offer = (text: string) => {
    if (!client.current) return;
    const writer = new Guacamole.StringWriter(client.current.createClipboardStream("text/plain"));
    writer.sendText(text);
    writer.sendEnd();
  };

  const [asked, setAsked] = useState<string[]>([]);
  const { send, session, end } = useSession(view, {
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

    let rounds = 0;
    setAsked([]);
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
    guac.onrequired = (parameters) => {
      const names = [...new Set(parameters)];
      if (names.some((name) => !Object.hasOwn(ASKS, name)))
        end("failed", "Guacamole asks for something that Postern cannot send.");
      else if (++rounds > ROUNDS) end("failed", "Guacamole keeps asking for the login.");
      else setAsked(names);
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
    const chord = (keysym: number) => {
      client.current?.sendKeyEvent(1, CONTROL);
      press(keysym);
      client.current?.sendKeyEvent(0, CONTROL);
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
      copy: () => {
        chord(C);
        target.focus();
      },
      paste: async () => {
        const text = await attempt(() => call<string>("clipboard.read"));
        if (text) offer(text);
        chord(V);
        target.focus();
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

  const answer = (values: Record<string, string>) => {
    setAsked([]);
    for (const name of asked) {
      const writer = new Guacamole.StringWriter(client.current!.createArgumentValueStream("text/plain", name));
      writer.sendText(values[name] ?? "");
      writer.sendEnd();
    }
    box.current?.focus();
  };

  return (
    <>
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
            .then((text) => text && offer(text))
            .catch(() => {});
        }}
      />
      {asked.length > 0 && view.state !== "failed" && view.state !== "closed" && (
        <SignIn name={view.node.name} asked={asked} onAnswer={answer} onCancel={() => end("closed")} />
      )}
    </>
  );
}

function SignIn(props: {
  name: string;
  asked: string[];
  onAnswer: (values: Record<string, string>) => void;
  onCancel: () => void;
}) {
  const [values, setValues] = useState<Record<string, string>>({});
  return (
    <div className="overlay">
      <form
        className="card"
        onSubmit={(e) => {
          e.preventDefault();
          props.onAnswer(values);
        }}
      >
        <h2>Sign in to {props.name}</h2>
        <p className="message">
          The computer behind this connection asks for a login. What you enter goes to it through the Guacamole server.
        </p>
        {props.asked.map((name, i) =>
          name === "password" ? (
            <SecretField
              key={name}
              label={ASKS[name]}
              autoFocus={!i}
              value={{ $secret: values[name] ?? "" }}
              onChange={(v) => setValues({ ...values, [name]: String(v.$secret || "") })}
            />
          ) : (
            <TextField
              key={name}
              label={ASKS[name]}
              autoFocus={!i}
              value={values[name] ?? ""}
              onChange={(value) => setValues({ ...values, [name]: value })}
            />
          ),
        )}
        <div className="row">
          <Button type="submit" tone="primary">
            Continue
          </Button>
          <Button onClick={props.onCancel}>Cancel</Button>
        </div>
      </form>
    </div>
  );
}
