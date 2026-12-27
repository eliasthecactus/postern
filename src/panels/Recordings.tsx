import { Terminal } from "@xterm/xterm";
import { Download, FileClock, Pause, Play, Search, Trash2 } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { call } from "../lib/bridge";
import { bytes, duration, when } from "../lib/format";
import { PROTOCOLS } from "../lib/model";
import { pickSave } from "../lib/platform";
import { ask, attempt, toast, useUi } from "../lib/store";
import { schemeOf } from "../lib/themes";
import type { Recording } from "../lib/types";
import { Button, IconButton, Modal, SelectField } from "../ui/kit";
import { fontStack } from "../views/TerminalView";

type Hit = { id: string; at: number; line: string };
type Moment = { at: number; data: string } | { at: number; cols: number; rows: number };

const save = async (r: Recording) => {
  const day = new Date(r.startedAt * 1000).toISOString().slice(0, 10);
  const name = `${r.name.replace(/[^\p{L}\p{N}._-]+/gu, "-")}-${day}.txt`;
  const path = await pickSave("Save a readable copy as", name, [
    { name: "Text", extensions: ["txt"] },
    { name: "asciinema recording", extensions: ["cast"] },
  ]);
  if (path && (await attempt(async () => (await call("recording.export", { id: r.id, path }), true))))
    toast("Saved. This copy is not encrypted.", "ok");
};

/** What servers printed, kept in encrypted files. */
export function RecordingsPage({
  title,
}: {
  title: (text: string, about?: ReactNode, action?: ReactNode) => ReactNode;
}) {
  const [list, setList] = useState<Recording[] | null>(null);
  const [playing, setPlaying] = useState<{ recording: Recording; at: number } | null>(null);
  const [text, setText] = useState("");
  const [found, setFound] = useState<{ text: string; hits: Hit[]; cut: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const load = async () => {
    const all = (await attempt(() => call<Recording[]>("recording.list"))) ?? [];
    setList(all.sort((a, b) => b.startedAt - a.startedAt));
  };
  // biome-ignore lint/correctness/useExhaustiveDependencies: asks once
  useEffect(() => void load(), []);
  const search = async () => {
    if (!text.trim()) return setFound(null);
    setBusy(true);
    const answer = await attempt(() => call<{ hits: Hit[]; cut: boolean }>("recording.search", { text }));
    if (answer) setFound({ text: text.trim(), ...answer });
    setBusy(false);
  };
  const remove = async (items: Recording[]) => {
    const title =
      items.length === 1 ? `Delete the recording of ${items[0].name}?` : `Delete ${items.length} recordings?`;
    if ((await ask({ title, message: "It cannot be restored.", confirm: "Delete", danger: true })) === null) return;
    await attempt(() => call("recording.delete", { ids: items.map((r) => r.id) }));
    await load();
  };
  return (
    <>
      {title(
        "Recordings",
        "What servers printed in terminals. Switch it on per connection, or in the bar below a terminal.",
        <Button disabled={!list?.length} onClick={() => list && void remove(list)}>
          Delete all
        </Button>,
      )}
      {!!list?.length && (
        <form
          className="with-button"
          onSubmit={(e) => {
            e.preventDefault();
            void search();
          }}
        >
          <input
            className="input"
            aria-label="Search in all recordings"
            placeholder="Search in all recordings"
            value={text}
            spellCheck={false}
            onChange={(e) => {
              setText(e.target.value);
              if (!e.target.value) setFound(null);
            }}
          />
          <Button type="submit" disabled={busy}>
            <Search size={14} />
            {busy ? "Searching" : "Search"}
          </Button>
        </form>
      )}
      {found && (
        <div className="stack">
          <h2>
            {found.hits.length
              ? `${found.cut ? "The first " : ""}${found.hits.length} ${found.hits.length === 1 ? "line" : "lines"} with “${found.text}”`
              : `Nothing found for “${found.text}”`}
          </h2>
          {found.hits.length > 0 && (
            <div className="list hits-list">
              {found.hits.map((hit, i) => {
                const recording = list?.find((r) => r.id === hit.id);
                return (
                  recording && (
                    <button
                      key={i}
                      type="button"
                      className="list-row"
                      onClick={() => setPlaying({ recording, at: hit.at })}
                    >
                      <span className="grow ellipsis mono">{hit.line}</span>
                      <span className="faint nowrap">
                        {recording.name}, {when(recording.startedAt + hit.at / 1000)}
                      </span>
                    </button>
                  )
                );
              })}
            </div>
          )}
        </div>
      )}
      {list &&
        !found &&
        (list.length ? (
          <div className="list">
            {list.map((r) => (
              <div key={r.id} className="list-row">
                <FileClock size={16} className="icon" />
                <div className="grow">
                  <div className="ellipsis">{r.name}</div>
                  <div className="faint ellipsis">
                    {[
                      when(r.startedAt),
                      r.endedAt && duration(r.endedAt - r.startedAt),
                      [r.username, r.target || PROTOCOLS[r.protocol]?.label].filter(Boolean).join("@"),
                      bytes(r.size),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                </div>
                <Button onClick={() => setPlaying({ recording: r, at: 0 })}>
                  <Play size={14} />
                  Play
                </Button>
                <IconButton label={`Save a readable copy of ${r.name}`} onClick={() => void save(r)}>
                  <Download size={15} />
                </IconButton>
                <IconButton label={`Delete the recording of ${r.name}`} onClick={() => void remove([r])}>
                  <Trash2 size={15} />
                </IconButton>
              </div>
            ))}
          </div>
        ) : (
          <p className="note">No recordings yet.</p>
        ))}
      {playing && <Player {...playing} onClose={() => setPlaying(null)} />}
    </>
  );
}

/** Longer pauses are cut short, because nobody wants to watch someone think. */
const LONGEST_PAUSE = 1500;
const decode = (data: string) => Uint8Array.from(atob(data), (c) => c.charCodeAt(0));

function Player({ recording, at: start, onClose }: { recording: Recording; at: number; onClose: () => void }) {
  const settings = useUi();
  const box = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const moments = useRef<Moment[]>([]);
  /** How many of them are on the screen. */
  const shown = useRef(0);
  const clock = useRef(0);
  const [now, setNow] = useState(0);
  const [end, setEnd] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [running, setRunning] = useState(false);
  const [speed, setSpeed] = useState("1");

  /** Shows everything up to a moment. Going back starts over, as a terminal cannot forget. */
  const show = useCallback((to: number) => {
    const target = terminal.current;
    if (!target) return;
    if (to < clock.current) {
      target.reset();
      shown.current = 0;
    }
    const list = moments.current;
    while (shown.current < list.length && list[shown.current].at <= to) {
      const moment = list[shown.current++];
      if ("data" in moment) target.write(decode(moment.data));
      else if (moment.cols && moment.rows) target.resize(moment.cols, moment.rows);
    }
    clock.current = to;
    setNow(to);
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: a player is made for one recording
  useEffect(() => {
    const created = new Terminal({
      allowProposedApi: true,
      cols: recording.cols || 80,
      rows: recording.rows || 24,
      disableStdin: true,
      fontFamily: fontStack(settings.fontFamily),
      fontSize: settings.fontSize,
      scrollback: settings.scrollback,
      theme: schemeOf(settings.scheme),
      // What a server once wrote gets no more rights than it had then.
      windowOptions: {},
      linkHandler: { activate: () => {} },
    });
    created.open(box.current!);
    terminal.current = created;
    let over = false;
    void (async () => {
      let piece: number | null = 1;
      while (piece !== null && !over) {
        const from: number = piece;
        const part = await attempt(() =>
          call<{ events: Moment[]; next: number | null }>("recording.read", { id: recording.id, piece: from }),
        );
        if (!part || over) break;
        moments.current.push(...part.events);
        setEnd(moments.current.at(-1)?.at ?? 0);
        piece = part.next;
      }
      if (over) return;
      setLoaded(true);
      show(start);
      setRunning(!start);
    })();
    return () => {
      over = true;
      terminal.current = null;
      created.dispose();
    };
  }, []);

  useEffect(() => {
    if (!running) return;
    let last = performance.now();
    let frame = requestAnimationFrame(function step(time) {
      const next = moments.current[shown.current];
      if (!next) return setRunning(false);
      let to = clock.current + (time - last) * Number(speed);
      last = time;
      if (next.at - to > LONGEST_PAUSE) to = next.at - LONGEST_PAUSE;
      show(to);
      frame = requestAnimationFrame(step);
    });
    return () => cancelAnimationFrame(frame);
  }, [running, speed, show]);

  return (
    <Modal label={`Recording of ${recording.name}`} onClose={onClose}>
      <div className="editor player">
        <div className="head">
          <h2 className="grow ellipsis">{recording.name}</h2>
          <span className="muted">{when(recording.startedAt + now / 1000)}</span>
        </div>
        <div className="screen-box grow" style={{ background: schemeOf(settings.scheme).background }}>
          <div ref={box} />
        </div>
        <div className="actions">
          <IconButton
            label={running ? "Pause" : "Play"}
            disabled={!loaded}
            onClick={() => {
              if (!running && shown.current >= moments.current.length) show(0);
              setRunning(!running);
            }}
          >
            {running ? <Pause size={16} /> : <Play size={16} />}
          </IconButton>
          <input
            type="range"
            className="grow"
            aria-label="Position"
            min={0}
            max={end || 1}
            value={Math.min(now, end)}
            disabled={!loaded}
            onChange={(e) => show(Number(e.target.value))}
          />
          <span className="faint nowrap">
            {loaded ? `${duration(now / 1000)} of ${duration(end / 1000)}` : "Loading"}
          </span>
          <div className="speed">
            <SelectField
              label="Speed"
              value={speed}
              onChange={setSpeed}
              options={["0.5", "1", "2", "4", "16"].map((v) => ({ value: v, label: `${v}×` }))}
            />
          </div>
          <Button onClick={() => void save(recording)}>Save a copy…</Button>
          <Button onClick={onClose}>Close</Button>
        </div>
      </div>
    </Modal>
  );
}
