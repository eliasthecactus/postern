import { ArrowRight } from "lucide-react";
import { useEffect, useState } from "react";
import { call } from "../lib/bridge";
import { type Side, sessionOf } from "../lib/files";
import { bytes } from "../lib/format";
import { attempt } from "../lib/store";
import { Button, Modal, Segmented, Switch } from "../ui/kit";

type Found = {
  id: string;
  new: number;
  changed: number;
  older: number;
  extra: number;
  folders: number;
  bytes: number;
  items: { name: string; state: "new" | "changed" | "older" | "extra"; size: number }[];
};
export type Ends = { here: { side: Side; path: string }; there: { side: Side; path: string; name: string } };

const STATES = { new: "New", changed: "Changed", older: "Newer in the target", extra: "Only in the target" };

/** Makes one folder like the other, in one direction. What will happen is on the screen before it does. */
export function SyncDialog({ here, there, onClose }: Ends & { onClose: () => void }) {
  const [way, setWay] = useState<"up" | "down">("up");
  const [found, setFound] = useState<Found | null>(null);
  const [remove, setRemove] = useState(false);
  const [older, setOlder] = useState(false);
  const [from, to] = way === "up" ? [here, there] : [there, here];

  // biome-ignore lint/correctness/useExhaustiveDependencies: compares again when the direction changes
  useEffect(() => {
    let over = false;
    setFound(null);
    setRemove(false);
    setOlder(false);
    void attempt(() =>
      call<Found>("files.compare", {
        from: sessionOf(from.side),
        source: from.path,
        to: sessionOf(to.side),
        target: to.path,
      }),
    ).then((answer) => {
      if (over) return;
      if (answer) setFound(answer);
      else onClose();
    });
    return () => {
      over = true;
    };
  }, [way]);

  const start = async () => {
    if (await attempt(() => call("files.sync", { plan: found?.id, delete: remove, older }))) onClose();
  };
  const copies = found ? found.new + found.changed + (older ? found.older : 0) : 0;
  const nothing = !!found && !copies && !found.folders && !(remove && found.extra);
  const shown = found?.items.filter((i) => (i.state === "extra" ? remove : i.state === "older" ? older : true)) ?? [];
  const more = copies + (remove && found ? found.extra : 0) - shown.length;
  const label = [
    copies > 0 && `Copy ${copies === 1 ? "one file" : `${copies} files`}`,
    remove && found?.extra && `${copies ? "delete" : "Delete"} ${found.extra}`,
  ];
  return (
    <Modal label="Synchronise folders" onClose={onClose}>
      <div className="dialog" style={{ width: 620 }}>
        <div className="head">
          <h2>Synchronise folders</h2>
          <div className="row">
            <Segmented
              label="Direction"
              value={way}
              onChange={setWay}
              options={[
                { value: "up", label: `This computer to ${there.name}` },
                { value: "down", label: `${there.name} to this computer` },
              ]}
            />
          </div>
          <p className="muted row mono ellipsis">
            <span className="ellipsis">{from.path}</span>
            <ArrowRight size={14} />
            <span className="ellipsis">{to.path}</span>
          </p>
        </div>
        <div className="content">
          {!found && <p className="muted">Comparing. Large folders take a moment.</p>}
          {found && (
            <>
              <p>
                {[
                  `${found.new} new`,
                  `${found.changed} changed`,
                  found.older && `${found.older} newer in the target`,
                  found.extra && `${found.extra} only in the target`,
                ]
                  .filter(Boolean)
                  .join(", ")}
                {found.bytes > 0 && ` · ${bytes(found.bytes)}`}
              </p>
              {found.older > 0 && (
                <Switch
                  label={`Replace ${found.older === 1 ? "the one that is" : `the ${found.older} that are`} newer in the target`}
                  hint="Someone changed them there after the copy here was made. That change would be lost."
                  checked={older}
                  onChange={setOlder}
                />
              )}
              {found.extra > 0 && (
                <Switch
                  label={`Delete what is only in the target (${found.extra})`}
                  hint={way === "up" ? "On a server this cannot be undone." : "On this computer it goes to the trash."}
                  checked={remove}
                  onChange={setRemove}
                />
              )}
              {shown.length > 0 && (
                <div className="sync-list">
                  <table className="table">
                    <tbody>
                      {shown.map((i) => (
                        <tr key={`${i.state}${i.name}`}>
                          <td className="mono ellipsis">{i.name}</td>
                          <td className={i.state === "extra" ? "bad" : "muted"}>
                            {i.state === "extra" ? "Will be deleted" : STATES[i.state]}
                          </td>
                          <td className="num faint">{bytes(i.size)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                  {more > 0 && <p className="faint more">And {more} more.</p>}
                </div>
              )}
              {nothing && <p className="note">There is nothing to copy. Both folders have the same files.</p>}
            </>
          )}
        </div>
        <div className="actions">
          <Button onClick={onClose}>Cancel</Button>
          <Button tone={remove ? "danger" : "primary"} disabled={!found || nothing} onClick={start}>
            {label.filter(Boolean).join(" and ") || (found?.folders ? "Create the folders" : "Synchronise")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
