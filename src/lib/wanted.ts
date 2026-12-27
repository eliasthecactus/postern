// What was asked for on the command line: opened as soon as there is a vault, or without one.

import { call } from "./bridge";
import { parseQuick } from "./quick";
import { attempt, getStore, open, openTemporary, reloadStatus, setStore, toast } from "./store";
import { pathOf } from "./tree";
import type { Invocation, Node, Offer } from "./types";

/** Connections with this name, or with this name at the end of their folders: `web01`, `Production/web01`. */
export function named(nodes: Node[], name: string): Node[] {
  const wanted = name.trim().replace(/^\/+/, "").toLowerCase();
  const all = nodes
    .filter((n) => n.kind === "connection")
    .map((node) => ({ node, path: [...pathOf(nodes, node), node.name].join("/").toLowerCase() }));
  const exact = all.filter(({ path }) => path === wanted);
  return (exact.length ? exact : all.filter(({ path }) => path.endsWith(`/${wanted}`))).map(({ node }) => node);
}

const running = () => Object.values(getStore().views).some((v) => v.state === "connected" || v.state === "connecting");

async function openWanted({ address, open: name, view, website }: Invocation) {
  if (website) {
    // Any page can open such a link, so all it gets is a question.
    const offer = await attempt(() => call<Offer>("website.open", { link: website }));
    if (offer && getStore().status?.unlocked) setStore({ palette: { side: null, offer } });
    return;
  }
  const how = { view: view ?? undefined };
  if (address) {
    const node = parseQuick(address, true);
    if (!node) return toast(`Postern does not understand the address ${address}.`, "bad");
    if (view === "tunnel") return toast("Only a saved connection can have tunnels.", "bad");
    if (view && node.protocol !== "ssh") return toast("Files can be shown for SSH connections only.", "bad");
    return open(node, how);
  }
  if (!name) return;
  const found = named(getStore().doc?.nodes ?? [], name);
  if (found.length > 1)
    return toast(`${found.length} connections match ${name}. Add the folder: Folder/${name}`, "bad");
  if (!found.length) return toast(`There is no connection called ${name}.`, "bad");
  if (view && !["ssh", "sftp"].includes(found[0].protocol))
    return toast(`${found[0].name} is not an SSH connection.`, "bad");
  await open(found[0], how);
}

/** `true` when there is more to look at, `false` when it has to wait for the user. */
async function step(next: Invocation): Promise<boolean> {
  const { status, wanted } = getStore();
  if (!status) return false;
  const rest = (first?: Invocation) => setStore({ wanted: first ? [first, ...wanted.slice(1)] : wanted.slice(1) });
  if (next.vault) {
    const other = next.vault !== status.vaultPath || status.temporary;
    if (other && (status.unlocked || running())) {
      toast("Another vault is open. Lock it and close its sessions first.", "bad");
      rest();
    } else {
      const path = next.vault;
      const done = !other || (await attempt(async () => (await call("vault.select", { path }), true)));
      rest(done && (next.address || next.open) ? { ...next, vault: null } : undefined);
      await reloadStatus(false);
    }
    return true;
  }
  if (!status.unlocked) {
    // Sessions behind the lock would end if another vault took its place, so that stays a decision.
    const alone = next.address && (next.withoutVault || !status.vaultExists) && !running();
    return !!alone && (await openTemporary());
  }
  rest();
  await openWanted(next);
  return true;
}

let busy = false;
export async function serveWanted() {
  if (busy) return;
  busy = true;
  try {
    for (let next = getStore().wanted[0]; next && (await step(next)); next = getStore().wanted[0]);
  } finally {
    busy = false;
  }
}

export async function takeInvocations() {
  const more = await call<Invocation[]>("app.invocations").catch(() => []);
  if (more.length) setStore((s) => ({ wanted: [...s.wanted, ...more] }));
  await serveWanted();
}
