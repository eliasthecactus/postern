import { newNode, PROTOCOLS } from "./model";
import type { Node, Protocol } from "./types";

const SCHEMES: Record<string, Protocol> = {
  ssh: "ssh",
  sftp: "sftp",
  rdp: "rdp",
  vnc: "vnc",
  telnet: "telnet",
  http: "web",
  https: "web",
};

/**
 * Reads what someone types into the quick-connect box: `host`, `user@host:port`, `rdp://host`, `https://page`.
 * Returns `null` for text that cannot be an address, so a search for "web server" offers no connection. Where
 * nobody searches, `bare` also takes a single word as a host.
 */
export function parseQuick(input: string, bare = false): Node | null {
  const text = input.trim().replace(/^ssh\s+(?=\S)/, "");
  if (!text || /\s/.test(text)) return null;
  const scheme = /^([a-z]+):\/\//i.exec(text)?.[1].toLowerCase();
  if (scheme && !SCHEMES[scheme]) return null;
  const protocol = scheme ? SCHEMES[scheme] : "ssh";
  const node = newNode("connection", null, protocol);
  if (protocol === "web") {
    if (!URL.canParse(text)) return null;
    return { ...node, name: new URL(text).host, web: { ...node.web, url: text } };
  }
  const rest = scheme ? text.slice(scheme.length + 3).replace(/\/+$/, "") : text;
  const at = rest.lastIndexOf("@");
  // Some addresses carry a password. It would end up in the title of the tab, so it is dropped and asked for.
  const username = at >= 0 ? rest.slice(0, at).replace(/:.*$/, "") : "";
  const address = /^(\[[0-9a-f:.%]+\]|[^:[\]/]+|[0-9a-f]*:[0-9a-f:]+)(?::(\d{1,5}))?$/i.exec(rest.slice(at + 1));
  if (!address) return null;
  const host = address[1].replace(/^\[|\]$/g, "");
  const port = address[2] ? Number(address[2]) : null;
  // A bare word is more likely a search than a host, unless it looks like an address.
  if (!bare && !scheme && at < 0 && !port && !/[.:]/.test(host) && host !== "localhost") return null;
  if (port !== null && (port < 1 || port > 65535)) return null;
  return {
    ...node,
    name: username ? `${username}@${host}` : host,
    host,
    port: port === PROTOCOLS[protocol].port ? null : port,
    auth: username || protocol === "rdp" ? { mode: "prompt", username } : { mode: "none" },
  };
}
