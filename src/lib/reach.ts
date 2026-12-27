import { call } from "./bridge";
import { attempt, getStore, setStore, toast } from "./store";

/** Tries the port of every directly reachable host once. */
export async function probe(quiet = false) {
  const nodes = getStore().doc?.nodes.filter((n) => n.kind === "connection" && n.host) ?? [];
  if (!nodes.length) return;
  const look = () => call<{ id: string; ms: number | null }[]>("net.probe", { ids: nodes.map((n) => n.id) });
  const result = quiet ? await look().catch(() => null) : await attempt(look);
  if (!result) return;
  setStore({ reach: Object.fromEntries(result.map((r) => [r.id, r.ms])) });
  if (!quiet) toast(`${result.filter((r) => r.ms !== null).length} of ${result.length} hosts answer.`);
}
