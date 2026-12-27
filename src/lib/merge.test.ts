import { describe, expect, test } from "vitest";
import { merge } from "./merge";
import { newNode } from "./model";

const base = { ...newNode("connection", null), id: "a", name: "web", host: "old.lan" };

describe("saving an editor that was open for a while", () => {
  test("keeps what someone else changed in the meantime", () => {
    const now = { ...base, host: "new.lan", ssh: { ...base.ssh, compression: true } };
    const mine = { ...base, notes: "mine", ssh: { ...base.ssh, startupCommand: "top" } };
    expect(merge(base, mine, now)).toEqual({
      ...base,
      host: "new.lan",
      notes: "mine",
      ssh: { ...base.ssh, compression: true, startupCommand: "top" },
    });
  });
  test("prefers what was typed here", () => {
    expect(merge(base, { ...base, host: "mine.lan" }, { ...base, host: "new.lan" }).host).toBe("mine.lan");
    expect(merge(base, { ...base, tags: ["b"] }, { ...base, tags: ["a"] }).tags).toEqual(["b"]);
  });
  test("never mixes two logins", () => {
    const auth = (username: string, password: boolean | string) =>
      ({ mode: "inline", username, password: { $secret: password } }) as unknown as typeof base.auth;
    const from = { ...base, auth: auth("root", true) };
    const mine = { ...from, auth: auth("root", "new") };
    const now = { ...from, auth: auth("admin", true) };
    expect(merge(from, mine, now).auth).toEqual(mine.auth);
    expect(merge(from, from, now).auth).toEqual(now.auth);
  });
});
