import { Columns2, FolderSync } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { dragOver, panels } from "../lib/files";
import { onFileDrop, pickFolder } from "../lib/platform";
import { handles, patchSettings, useUi, type View } from "../lib/store";
import { under } from "../ui/drag";
import { IconButton } from "../ui/kit";
import { FilePane } from "./FilePane";
import { type Ends, SyncDialog } from "./SyncDialog";
import { useSession } from "./useSession";

/** The files of a server, alone or next to those of this computer. */
export function FilesView({ view, visible }: { view: View; visible: boolean }) {
  useSession(view, { request: () => (view.node.protocol === "sftp" ? {} : { view: "sftp" }) });
  const { filesBeside } = useUi();
  const [here, there] = [`${view.id}/here`, `${view.id}/there`];
  /** The list that was used last gets the keys. */
  const last = useRef(there);
  const [syncing, setSyncing] = useState<Ends | null>(null);

  useEffect(() => {
    const panel = () => panels.get(last.current) ?? panels.get(there);
    handles.set(view.id, {
      focus: () => panel()?.focus(),
      copy: () => panel()?.copy(),
      paste: () => panel()?.paste(),
    });
    return () => void handles.delete(view.id);
  }, [view.id, there]);

  useEffect(() => {
    if (!visible) return;
    return onFileDrop((e) => {
      const area = e.type === "leave" ? undefined : under(e.x, e.y, "files")?.dataset.files;
      // Another list on the screen has a listener of its own.
      if (area && area !== here && area !== there) return;
      dragOver((e.type === "over" && area) || null);
      if (e.type === "drop" && area) panels.get(area)?.take(null, e.paths, e.x, e.y);
    });
  }, [visible, here, there]);

  const synchronise = async () => {
    const server = panels.get(there)?.folder();
    const local = panels.get(here)?.folder() ?? (await pickFolder("Synchronise with this folder"));
    if (server && local)
      setSyncing({ here: { side: null, path: local }, there: { side: view.id, path: server, name: view.node.name } });
  };
  const use = (id: string) => () => {
    last.current = id;
  };

  const live = view.state === "connected" && view.session;
  return (
    <div className="files">
      <div className="file-panes">
        {filesBeside && (
          <div className="half" onFocusCapture={use(here)}>
            <FilePane id={here} side={null} ready other={{ id: there, toward: "right" }} title="This computer" />
          </div>
        )}
        <div className="half" onFocusCapture={use(there)}>
          <FilePane
            id={there}
            side={view.id}
            ready={live}
            other={filesBeside ? { id: here, toward: "left" } : null}
            title={filesBeside ? view.node.name : undefined}
            tools={
              <>
                <IconButton label="Synchronise folders…" disabled={!live} onClick={() => void synchronise()}>
                  <FolderSync size={15} />
                </IconButton>
                <IconButton
                  label={filesBeside ? "Show the server only" : "Show this computer beside it"}
                  on={filesBeside}
                  onClick={() => void patchSettings({ ui: { filesBeside: !filesBeside } })}
                >
                  <Columns2 size={15} />
                </IconButton>
              </>
            }
          />
        </div>
      </div>
      {syncing && <SyncDialog {...syncing} onClose={() => setSyncing(null)} />}
    </div>
  );
}
