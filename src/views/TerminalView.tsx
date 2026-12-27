import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { type IDisposable, Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { ChevronDown, ChevronUp, ClipboardPaste, Copy, Eraser, KeyRound, Search, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { copyFiles } from "../lib/files";
import { isMac, keyHint, shortcut } from "../lib/keys";
import { cleanPaste, linesRun } from "../lib/paste";
import { onFileDrop, openLink } from "../lib/platform";
import {
  ask,
  attempt,
  broadcastTargets,
  copyText,
  getStore,
  handles,
  patchView,
  toast,
  typePassword,
  ui,
  useStore,
  useUi,
  type View,
} from "../lib/store";
import { type Asks, isQuestion, sudoAsks, Typed } from "../lib/sudo";
import { schemeOf } from "../lib/themes";
import { under } from "../ui/drag";
import { Button, IconButton } from "../ui/kit";
import { openMenu } from "../ui/menu";
import { useSession } from "./useSession";

const encoder = new TextEncoder();
export const fontStack = (family: string) =>
  `${family ? `"${family}", ` : ""}"JetBrains Mono", ui-monospace, Menlo, Consolas, monospace`;

/** A path for the command line of this computer. */
const quotePath = (path: string) =>
  /^[\w./:\\~+@-]+$/.test(path)
    ? path
    : /^[A-Za-z]:|^\\\\/.test(path)
      ? `"${path}"`
      : `'${path.replaceAll("'", "'\\''")}'`;

/** Files that were pasted or dropped: their paths for a shell here, the files themselves for a server. */
async function takeFiles(view: View, terminal: Terminal, paths: string[]) {
  const { protocol } = view.node;
  if (protocol === "local") {
    terminal.paste(paths.map(quotePath).join(" "));
    return terminal.focus();
  }
  if (protocol !== "ssh") return toast("Files can be sent to SSH connections only.");
  const name = paths.length === 1 ? (paths[0].split(/[\\/]/).pop() ?? "it") : `${paths.length} items`;
  const folder = await ask({
    title: `Upload ${name}?`,
    message: "The folder on the server, as seen from your home folder there.",
    confirm: "Upload",
    input: { label: "Folder", value: "." },
  });
  if (folder) await copyFiles(null, paths, view.id, folder);
  terminal.focus();
}

async function paste(view: View, terminal: Terminal) {
  // The name of a copied file is on the clipboard too, as text, so the files come first.
  const files = await call<string[]>("clipboard.files").catch(() => []);
  if (files.length) return takeFiles(view, terminal, files);
  const text = await attempt(() => call<string>("clipboard.read"));
  if (text) await pasteText(terminal, text);
}

async function pasteText(terminal: Terminal, raw: string) {
  const text = cleanPaste(raw);
  const lines = linesRun(text);
  // Shells with bracketed paste wait for Enter. Others would run each line at once.
  if (lines > 0 && ui().pasteWarning && !terminal.modes.bracketedPasteMode) {
    const answer = await ask({
      title: lines === 1 ? "Paste a line that ends with Enter?" : `Paste ${lines} lines?`,
      message: lines === 1 ? "It runs as soon as it arrives." : "Each line runs as soon as it arrives.",
      confirm: "Paste",
    });
    if (answer === null) return;
  }
  terminal.paste(text);
  terminal.focus();
}

export function TerminalView({ view, visible }: { view: View; visible: boolean }) {
  const settings = useUi();
  const box = useRef<HTMLDivElement>(null);
  const term = useRef<{ terminal: Terminal; fit: FitAddon; search: SearchAddon } | null>(null);
  const latest = useRef(view);
  latest.current = view;
  const [finding, setFinding] = useState(false);
  const [asking, setAsking] = useState<"above" | "below" | null>(null);
  const { node } = view;

  const { send, session } = useSession(view, {
    request: () => ({ cols: term.current?.terminal.cols ?? 80, rows: term.current?.terminal.rows ?? 24 }),
    onBytes: (bytes) => {
      const id = session();
      term.current?.terminal.write(
        bytes,
        () => id && void call("session.ack", { id, bytes: bytes.length }).catch(() => {}),
      );
      if (!visible && !getStore().views[view.id]?.unread) patchView(view.id, { unread: true });
    },
    onEvent: (event) => {
      const write = (text: string) => term.current?.terminal.writeln(`\r\n\x1b[2m${text}\x1b[0m`);
      // The terminal shows remote text with its escape codes, so a banner may only carry plain characters.
      if (event.type === "banner")
        term.current?.terminal.writeln(
          event.message.replace(/[^\n\x20-\x7e\u00a0-\uffff]/g, "").replace(/\n/g, "\r\n"),
        );
      if (event.type === "exit") write(`The shell ended with status ${event.status}.`);
      if (event.type === "status" && event.state !== "connecting" && term.current)
        term.current.terminal.options.disableStdin = event.state !== "connected";
    },
  });

  // Created before the session effect of the same commit needs its size: this hook runs in a layout effect.
  const recheck = useRef(() => {});
  const created = useRef(false);
  if (!created.current) {
    created.current = true;
    const terminal = new Terminal({
      allowProposedApi: true,
      fontFamily: fontStack(settings.fontFamily),
      fontSize: node.terminal.fontSize ?? settings.fontSize,
      cursorStyle: settings.cursor,
      cursorBlink: true,
      scrollback: settings.scrollback,
      theme: schemeOf(node.terminal.scheme || settings.scheme),
      macOptionIsMeta: false,
      macOptionClickForcesSelection: true,
      rightClickSelectsWord: false,
      minimumContrastRatio: 1,
      // A server must not be able to write to the clipboard or resize the window.
      windowOptions: {},
      linkHandler: { activate: (_, url) => openLink(url) },
    });
    const fit = new FitAddon();
    const search = new SearchAddon();
    terminal.loadAddon(fit);
    terminal.loadAddon(search);
    terminal.loadAddon(new Unicode11Addon());
    terminal.loadAddon(new WebLinksAddon((_, url) => openLink(url)));
    terminal.unicode.activeVersion = "11";
    term.current = { terminal, fit, search };
  }

  useEffect(() => {
    const { terminal, fit } = term.current!;
    const element = box.current!;
    terminal.open(element);
    terminal.attachCustomKeyEventHandler((e) => {
      const key = shortcut(e);
      if (!key) return true;
      if (e.type !== "keydown") return false;
      if (key === "c" && terminal.hasSelection()) {
        void copyText(terminal.getSelection());
        e.preventDefault();
      } else if (key === "v") {
        void paste(latest.current, terminal);
        e.preventDefault();
      }
      // Everything else on this modifier belongs to the app.
      return false;
    });
    const typing = new Typed();
    // The last question of `sudo`, to tell an answer from the next command. Its text and not its place, because
    // tmux and a full buffer bring the next prompt to the same line.
    let question = "";
    const cursor = () => {
      const { active } = terminal.buffer;
      const at = active.baseY + active.cursorY;
      let first = at;
      while (first > 0 && active.getLine(first)?.isWrapped) first--;
      let above = first - 1;
      while (above > 0 && active.getLine(above)?.isWrapped) above--;
      const read = (from: number, to: number) =>
        Array.from({ length: Math.max(0, to - from) }, (_, i) =>
          active.getLine(from + i)?.translateToString(from + i === to - 1),
        ).join("");
      const line = read(first, at) + (active.getLine(at)?.translateToString(false, 0, active.cursorX) ?? "");
      return { line, before: above < 0 ? "" : read(above, first) };
    };
    const type = (text: string) => {
      typing.add(text, question !== "" && cursor().line.startsWith(question));
      setAsking(null);
      send(encoder.encode(text));
    };
    const answerWith = async (enter: boolean) => {
      const id = session();
      if (!id) return;
      typing.use();
      setAsking(null);
      await attempt(() => call("session.typePassword", { id, enter }));
      terminal.focus();
    };
    const look = (): Asks => {
      const { line, before } = cursor();
      const asks = sudoAsks(line, before, getStore().views[view.id]?.username ?? "");
      if (asks) question = line.trimEnd();
      return asks;
    };
    const check = () => {
      const { views, status } = getStore();
      const how = ui().sudo;
      if (how === "off" || !views[view.id]?.password || !status?.unlocked) return setAsking(null);
      const asks = look();
      if (asks === "sure" && how === "type" && typing.fresh()) void answerWith(true);
      else {
        // Not on top of what is being read: the question is where the cursor is.
        const half = terminal.buffer.active.cursorY < terminal.rows / 2 ? "below" : "above";
        setAsking(asks && typing.clean ? half : null);
      }
    };
    recheck.current = check;
    const parsed = terminal.onWriteParsed(check);
    // A server can make the terminal answer, for example with its cursor position. Such answers go back to that
    // server only. xterm says which data came from the user, but not in its public interface.
    let typed = false;
    const core = (terminal as unknown as { _core: { coreService: { onUserInput(f: () => void): IDisposable } } })._core;
    const input = core.coreService.onUserInput(() => {
      typed = true;
    });
    const data = terminal.onData((text) => {
      const user = typed;
      typed = false;
      if (!user) send(encoder.encode(text));
      else for (const id of broadcastTargets(view.id)) (id === view.id ? type : handles.get(id)?.type)?.(text);
    });
    // Mouse reports in the old encoding are bytes, not text.
    const binary = terminal.onBinary((text) => send(Uint8Array.from(text, (c) => c.charCodeAt(0))));
    const resized = terminal.onResize(({ cols, rows }) => {
      const id = session();
      if (id) void call("session.resize", { id, cols, rows }).catch(() => {});
    });
    const selected = terminal.onSelectionChange(() => {
      if (ui().copyOnSelect && terminal.hasSelection())
        void call("clipboard.write", { text: terminal.getSelection() }).catch(() => {});
    });
    const measure = () => {
      if (element.clientWidth > 40 && element.clientHeight > 30) fit.fit();
    };
    measure();
    void document.fonts.ready.then(measure);
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    handles.set(view.id, {
      focus: () => terminal.focus(),
      copy: () => {
        if (terminal.hasSelection()) void copyText(terminal.getSelection());
      },
      paste: () => void paste(latest.current, terminal),
      type,
      find: () => setFinding(true),
      text: () => textOf(terminal),
      password: async () => {
        if (look()) return answerWith(typing.clean);
        // At a prompt of the shell the password would be readable on the screen, and end up in its history.
        const answer = isQuestion(cursor().line)
          ? ""
          : await ask({
              title: "Type the password here?",
              message: "Nothing seems to ask for one, so it may show up on the screen.",
              confirm: "Type it",
              danger: true,
            });
        if (answer !== null) await answerWith(false);
        terminal.focus();
      },
    });
    terminal.focus();
    return () => {
      observer.disconnect();
      for (const d of [input, data, binary, parsed, resized, selected]) d.dispose();
      handles.delete(view.id);
      terminal.dispose();
      created.current = false;
      term.current = null;
    };
  }, [view.id, send, session]);

  useEffect(() => {
    if (!visible) return;
    return onFileDrop((e) => {
      const terminal = term.current?.terminal;
      if (e.type !== "drop" || !terminal || under(e.x, e.y, "pane")?.dataset.pane !== view.id) return;
      if (latest.current.state === "connected") void takeFiles(latest.current, terminal, e.paths);
    });
  }, [visible, view.id]);

  // `sudo` may have given up behind the lock, without a word to the terminal since.
  const unlocked = useStore((s) => !!s.status?.unlocked);
  // biome-ignore lint/correctness/useExhaustiveDependencies: these decide whether there is an offer
  useEffect(() => recheck.current(), [unlocked, settings.sudo, view.password]);

  useEffect(() => {
    const options = term.current?.terminal.options;
    if (!options) return;
    options.theme = schemeOf(node.terminal.scheme || settings.scheme);
    options.fontSize = node.terminal.fontSize ?? settings.fontSize;
    options.fontFamily = fontStack(settings.fontFamily);
    options.cursorStyle = settings.cursor;
    options.scrollback = settings.scrollback;
    term.current?.fit.fit();
  }, [node.terminal, settings]);

  // Browsers keep only a few WebGL contexts alive, so just the visible terminals get one.
  useEffect(() => {
    if (!visible) return;
    let addon: WebglAddon | null = null;
    // A font file is loaded when its first letter is needed. The letters drawn until then come from another font,
    // and would be used again and again.
    const redraw = () => term.current?.terminal.clearTextureAtlas();
    document.fonts.addEventListener("loadingdone", redraw);
    try {
      addon = new WebglAddon();
      addon.onContextLoss(() => addon?.dispose());
      term.current?.terminal.loadAddon(addon);
    } catch {
      addon = null; // The DOM renderer takes over.
    }
    return () => {
      document.fonts.removeEventListener("loadingdone", redraw);
      try {
        addon?.dispose();
      } catch {
        // Already gone with the terminal.
      }
    };
  }, [visible]);

  const background = schemeOf(node.terminal.scheme || settings.scheme).background;
  return (
    <>
      <div
        className="term"
        style={{ background }}
        onContextMenu={(e) => {
          const terminal = term.current?.terminal;
          if (!terminal) return;
          openMenu(e, [
            {
              label: "Copy",
              icon: <Copy size={14} />,
              hint: keyHint("C"),
              disabled: !terminal.hasSelection(),
              run: () => void copyText(terminal.getSelection()),
            },
            {
              label: "Paste",
              icon: <ClipboardPaste size={14} />,
              hint: keyHint("V"),
              run: () => void paste(view, terminal),
            },
            null,
            { label: "Find", icon: <Search size={14} />, hint: keyHint("F"), run: () => setFinding(true) },
            { label: "Select all", run: () => terminal.selectAll() },
            { label: "Copy everything", run: () => void copyText(textOf(terminal)) },
            { label: "Clear", icon: <Eraser size={14} />, run: () => terminal.clear() },
          ]);
        }}
        onAuxClick={(e) => {
          if (e.button === 1 && !isMac && term.current) void paste(view, term.current.terminal);
        }}
        onPasteCapture={(e) => {
          const text = e.clipboardData.getData("text");
          e.preventDefault();
          e.stopPropagation();
          if (!term.current) return;
          if (e.clipboardData.files.length) void paste(view, term.current.terminal);
          else if (text) void pasteText(term.current.terminal, text);
        }}
      >
        <div ref={box} style={{ height: "100%" }} />
      </div>
      {asking && !finding && view.state === "connected" && (
        <div className={`find offer ${asking}`} role="status">
          <KeyRound size={14} />
          <span>sudo asks for the password</span>
          <Button tone="primary" title={keyHint("P")} onClick={() => typePassword(view.id)}>
            Type it
          </Button>
          <IconButton
            label="Not now"
            small
            onClick={() => {
              setAsking(null);
              term.current?.terminal.focus();
            }}
          >
            <X size={14} />
          </IconButton>
        </div>
      )}
      {finding && term.current && (
        <Find
          search={term.current.search}
          onClose={() => {
            setFinding(false);
            term.current?.terminal.focus();
          }}
        />
      )}
    </>
  );
}

/** The whole buffer, with lines that only wrapped put back together. */
function textOf(terminal: Terminal): string {
  const { active } = terminal.buffer;
  const lines: string[] = [];
  for (let at = 0; at < active.length; at++) {
    const line = active.getLine(at);
    if (!line) continue;
    const text = line.translateToString(!active.getLine(at + 1)?.isWrapped);
    if (line.isWrapped && lines.length) lines[lines.length - 1] += text;
    else lines.push(text);
  }
  return lines.join("\n").trimEnd();
}

function Find({ search, onClose }: { search: SearchAddon; onClose: () => void }) {
  const [text, setText] = useState("");
  const [count, setCount] = useState("");
  useEffect(() => {
    const listener = search.onDidChangeResults(({ resultIndex, resultCount }) =>
      setCount(resultCount ? `${resultIndex + 1}/${resultCount}` : "0"),
    );
    return () => {
      listener.dispose();
      search.clearDecorations();
    };
  }, [search]);
  const options = {
    decorations: {
      matchBackground: "#7a5a1f",
      activeMatchBackground: "#f2a93b",
      matchOverviewRuler: "#7a5a1f",
      activeMatchColorOverviewRuler: "#f2a93b",
    },
  };
  const go = (back: boolean, value = text) =>
    back ? search.findPrevious(value, options) : search.findNext(value, options);
  return (
    <div
      className="find"
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Escape") onClose();
        if (e.key === "Enter") go(!e.shiftKey);
      }}
    >
      <input
        className="input"
        aria-label="Find in terminal"
        placeholder="Find"
        autoFocus
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          if (e.target.value) go(true, e.target.value);
          else setCount("");
        }}
      />
      <span className="faint" style={{ minWidth: 36, textAlign: "center" }}>
        {count}
      </span>
      <IconButton label="Older match" small onClick={() => go(true)}>
        <ChevronUp size={14} />
      </IconButton>
      <IconButton label="Newer match" small onClick={() => go(false)}>
        <ChevronDown size={14} />
      </IconButton>
      <IconButton label="Close" small onClick={onClose}>
        <X size={14} />
      </IconButton>
    </div>
  );
}
