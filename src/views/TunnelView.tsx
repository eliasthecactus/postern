import { Copy, Play } from "lucide-react";
import { call } from "../lib/bridge";
import { attempt, copyText, edit, type View } from "../lib/store";
import type { Forward } from "../lib/types";
import { Button, IconButton } from "../ui/kit";
import { useSession } from "./useSession";

export function describeForward(f: Forward): string {
  const from = `${f.bindHost || "127.0.0.1"}:${f.bindPort || "any port"}`;
  const to = `${f.targetHost}:${f.targetPort}`;
  if (f.kind === "dynamic") return `SOCKS proxy on ${from}`;
  return f.kind === "local" ? `${from} here → ${to} behind the server` : `${from} on the server → ${to} here`;
}

export function TunnelView({ view }: { view: View }) {
  const { session } = useSession(view, { request: () => ({ view: "tunnel" }) });
  const { forwards } = view.node.ssh;
  const start = (forward: Forward) => attempt(async () => call("forward.start", { id: session(), forward }));
  return (
    <div className="files">
      <div className="sheet" style={{ padding: 20, overflow: "auto" }}>
        <div className="stack" style={{ maxWidth: 720 }}>
          <div>
            <h2>Tunnels through {view.node.name}</h2>
            <p className="muted">They stay open as long as this tab does.</p>
          </div>
          {forwards.length === 0 && (
            <div className="empty">
              No tunnels are set up for this connection.
              <Button onClick={() => edit(view.node)}>Add one in the connection</Button>
            </div>
          )}
          {forwards.length > 0 && (
            <div className="list">
              {forwards.map((f) => {
                const live = view.forwards[f.id];
                const address = `${f.bindHost || "127.0.0.1"}:${live?.port ?? f.bindPort}`;
                return (
                  <div key={f.id} className="list-row">
                    <span className={`dot ${live?.state === "listening" ? "up" : live ? "down" : ""}`} />
                    <div className="grow">
                      <div>{f.name || describeForward(f)}</div>
                      <div className="faint selectable">
                        {live?.state === "failed"
                          ? live.message
                          : live
                            ? `Listening on ${address}`
                            : describeForward(f)}
                      </div>
                    </div>
                    {live?.state === "listening" && f.kind !== "remote" && (
                      <IconButton label="Copy the address" onClick={() => copyText(address)}>
                        <Copy size={15} />
                      </IconButton>
                    )}
                    {live?.state !== "listening" && view.state === "connected" && (
                      <IconButton label="Start" onClick={() => start(f)}>
                        <Play size={15} />
                      </IconButton>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
