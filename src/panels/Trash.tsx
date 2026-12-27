import { RotateCcw, Trash2 } from "lucide-react";
import type { ReactNode } from "react";
import { call } from "../lib/bridge";
import { when } from "../lib/format";
import { ask, attempt, restoreTrash, toast } from "../lib/store";
import type { Doc, Trashed } from "../lib/types";
import { Button, IconButton } from "../ui/kit";

export function describe(entry: Trashed): string {
  const more = entry.count - entry.names.length;
  return entry.names.join(", ") + (more > 0 ? ` and ${more} more` : "");
}

/** What was deleted in the last 30 days. */
export function TrashPage({
  doc,
  title,
}: {
  doc: Doc;
  title: (text: string, about?: ReactNode, action?: ReactNode) => ReactNode;
}) {
  const empty = async () => {
    const message = "Everything in it is gone for good. Only a backup of the vault still has it.";
    if ((await ask({ title: "Empty the trash?", message, confirm: "Empty it", danger: true })) !== null)
      await attempt(() => call("trash.empty"));
  };
  const forget = async (entry: Trashed) => {
    const message = "It cannot be restored afterwards.";
    if (
      (await ask({ title: `Delete ${describe(entry)} for good?`, message, confirm: "Delete", danger: true })) !== null
    )
      await attempt(() => call("trash.delete", { id: entry.id }));
  };
  const restore = async (entry: Trashed) => {
    await restoreTrash(entry.id);
    toast(`${describe(entry)} is back.`, "ok");
  };
  return (
    <>
      {title(
        "Trash",
        "What you delete stays here for 30 days, encrypted like the rest of the vault.",
        <Button disabled={!doc.trash.length} onClick={empty}>
          Empty the trash
        </Button>,
      )}
      {doc.trash.length ? (
        <div className="list">
          {doc.trash.map((entry) => (
            <div key={entry.id} className="list-row">
              <Trash2 size={16} className="icon" />
              <div className="grow">
                <div className="ellipsis">{describe(entry)}</div>
                <div className="faint ellipsis">Deleted {when(entry.at)}</div>
              </div>
              <Button onClick={() => void restore(entry)}>
                <RotateCcw size={14} />
                Restore
              </Button>
              <IconButton label={`Delete ${describe(entry)} for good`} onClick={() => void forget(entry)}>
                <Trash2 size={15} />
              </IconButton>
            </div>
          ))}
        </div>
      ) : (
        <p className="note">The trash is empty.</p>
      )}
    </>
  );
}
