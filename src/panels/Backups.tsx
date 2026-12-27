import { History } from "lucide-react";
import { useEffect, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { bytes, when } from "../lib/format";
import { ask, attempt, refresh, toast } from "../lib/store";
import { Button } from "../ui/kit";

type Backup = { stamp: number; size: number };
type Look = { connections: number; credentials: number; missing: number; names: string[] };

/** Earlier states of the vault, and ways back to them. */
export function Backups() {
  const [list, setList] = useState<Backup[] | null>(null);
  const [open, setOpen] = useState<{ stamp: number; look: Look; password: string | null } | null>(null);
  const load = async () => setList((await attempt(() => call<Backup[]>("backup.list"))) ?? []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: asks once
  useEffect(() => void load(), []);

  const look = async (stamp: number, password: string | null = null): Promise<void> => {
    try {
      setOpen({ stamp, password, look: await call<Look>("backup.look", { stamp, password }) });
    } catch (e) {
      const { code, message } = errorOf(e);
      if (code !== "wrong-password") return toast(message, "bad");
      const typed = await ask({
        title: "This backup has another password",
        message: password
          ? "That password did not work."
          : "It is from before the master password was changed. Enter the one from that time.",
        confirm: "Open",
        input: { label: "Password", value: "", secret: true },
      });
      if (typed) await look(stamp, typed);
    }
  };
  const restore = async (all: boolean) => {
    if (!open) return;
    const { stamp, password } = open;
    if (all) {
      const message =
        "Your own connections, credentials, snippets and the rest go back to that state. Shared vaults stay as they are. The state of now is kept as a backup first.";
      const title = `Go back to ${when(stamp)}?`;
      if ((await ask({ title, message, confirm: "Go back", danger: true })) === null) return;
    }
    const count = await attempt(() => call<number>("backup.restore", { stamp, password, all }));
    if (count === undefined) return;
    toast(
      all ? `The vault is as it was on ${when(stamp)}.` : `${count} ${count === 1 ? "entry" : "entries"} restored.`,
      "ok",
    );
    setOpen(null);
    await refresh();
    await load();
  };

  return (
    <div className="setting-group">
      <h2>Backups</h2>
      <p className="muted">
        Made at most once an hour, before the vault changes. The last ten are kept, one for each day of the last month,
        and one for each month of the last year.
      </p>
      {list && !list.length && <p className="note">There is no backup yet. The first one is made with a change.</p>}
      {!!list?.length && (
        <div className="list backups">
          {list.map(({ stamp, size }) => (
            <div key={stamp} className="list-row">
              <History size={16} className="icon" />
              <div className="grow">
                <div>{when(stamp)}</div>
                {open?.stamp === stamp ? (
                  <div className="faint">
                    {open.look.connections} connections, {open.look.credentials} credentials.{" "}
                    {open.look.missing
                      ? `Not in the vault any more: ${open.look.names.join(", ")}${open.look.missing > open.look.names.length ? ` and ${open.look.missing - open.look.names.length} more` : ""}.`
                      : "Every connection in it is still in the vault."}
                  </div>
                ) : (
                  <div className="faint">{bytes(size)}</div>
                )}
              </div>
              {open?.stamp === stamp ? (
                <>
                  <Button onClick={() => void restore(false)}>Bring back what is missing</Button>
                  <Button tone="danger" onClick={() => void restore(true)}>
                    Go back to it…
                  </Button>
                </>
              ) : (
                <Button onClick={() => void look(stamp)}>Look inside</Button>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
