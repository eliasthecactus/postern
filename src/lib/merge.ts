type Fields = Record<string, unknown>;

const same = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

/** Things that only make sense as a whole, such as a login, are never mixed from two sides. */
const mixable = (value: unknown): value is Fields =>
  !!value &&
  typeof value === "object" &&
  !Array.isArray(value) &&
  !["mode", "type", "$secret"].some((key) => key in value);

/**
 * What an editor should save when the entry has changed since it was opened: its own changes, and
 * everything else as it is now. The engine does the same for changes that meet on the server.
 */
export function merge<T>(base: T, mine: T, now: T): T {
  if (same(mine, base)) return now;
  if (same(now, base) || !mixable(base) || !mixable(mine) || !mixable(now)) return mine;
  const from: Fields = base;
  const [ours, theirs]: Fields[] = [mine, now];
  const keys = new Set([...Object.keys(ours), ...Object.keys(theirs)]);
  return Object.fromEntries([...keys].map((key) => [key, merge(from[key], ours[key], theirs[key])])) as T;
}
