import type { Doc, Node, Role, Share } from "./types";

export const ROLES: Record<Role, { label: string; may: string }> = {
  viewer: { label: "Can use", may: "Sees and uses everything in it." },
  editor: { label: "Can edit", may: "Adds, changes and removes entries too." },
  owner: { label: "Owner", may: "Decides about members too." },
};

const RANK: Record<Role, number> = { viewer: 0, editor: 1, owner: 2 };

export function roleIn(share: Share | undefined): Role | null {
  const me = share?.roster.members[share.me];
  return me?.active ? me.role : null;
}

/** Whether we may change things there. Our own part of the vault is always ours. */
export function mayEdit(doc: Doc, share: string | null): boolean {
  if (!share) return true;
  const role = roleIn(doc.shares.find((s) => s.id === share));
  return !!role && RANK[role] >= RANK.editor;
}

export const nameOf = (doc: Doc, share: string | null) =>
  doc.nodes.find((n) => n.id === share)?.name ?? doc.shares.find((s) => s.id === share)?.name ?? "";

/** The shared vault that an entry in this folder belongs to. */
export function shareAt(doc: Doc, folder: string | null): string | null {
  const found = doc.nodes.find((n) => n.id === folder);
  return found?.share ?? null;
}

export const isShareRoot = (node: Node) => !!node.share && node.share === node.id;

/** Where new things can go: our own part, and every shared vault that we may change. */
export const places = (doc: Doc) =>
  doc.shares.filter((s) => mayEdit(doc, s.id)).map((s) => ({ value: s.id, label: nameOf(doc, s.id) }));

export const members = (share: Share) =>
  Object.entries(share.roster.members)
    .filter(([, m]) => m.active)
    .map(([id, m]) => ({ id, ...m }))
    .sort((a, b) => RANK[b.role] - RANK[a.role] || a.name.localeCompare(b.name));

/** Everyone who joins with it right away gets in without anyone looking, so it is worth saying. */
export function describeInvite(invite: Share["roster"]["invites"][string], now = Date.now() / 1000): string {
  const uses =
    invite.uses === null ? "any number of people" : invite.uses === 1 ? "one person" : `${invite.uses} people`;
  const days = Math.ceil((invite.expires - now) / 86400);
  const until = !invite.expires ? "does not expire" : days <= 1 ? "for one more day" : `for ${days} more days`;
  return `For ${uses}, ${until}, ${invite.approval ? "with your approval" : "without asking you"}`;
}

export const isOpen = (invite: Share["roster"]["invites"][string], now = Date.now() / 1000) =>
  invite.uses !== 0 && (!invite.expires || invite.expires >= now);
