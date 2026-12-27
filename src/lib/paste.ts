/**
 * Pasted text without control characters. An escape sequence hidden in it could end the shell's bracketed paste
 * and run what follows, and other codes could press keys nobody sees.
 */
export function cleanPaste(text: string): string {
  const kept = (c: string) => {
    const code = c.charCodeAt(0);
    return c === "\t" || c === "\n" || c === "\r" || (code >= 0x20 && code < 0x7f) || code > 0x9f;
  };
  return [...text].filter(kept).join("");
}

/** How many lines a shell without bracketed paste would run at once. */
export function linesRun(text: string): number {
  return text.match(/\r\n|\r|\n/g)?.length ?? 0;
}
