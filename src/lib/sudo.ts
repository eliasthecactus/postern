// Finds out when `sudo` waits for a password, from what the terminal shows.
//
// A server can print whatever it likes, so this decides only what is offered. Whether the password is typed without
// a question is the user's choice, and then only right after they pressed Enter, once.

/** Seconds after Enter in which a question can still be the answer to that command. */
const FRESH = 15;

export type Asks = "sure" | "maybe" | null;

/** The name as `sudo` prints it: without the Windows domain in front or behind. */
const plain = (user: string) => user.toLowerCase().replace(/^.*\\/, "").replace(/@.*$/, "");

/** Whether a line is the question of `sudo` for this user. `before` is the line above it. */
export function sudoAsks(line: string, before: string, user: string): Asks {
  const text = line.trimEnd();
  if (!/[:：]$/.test(text)) return null;
  const tag = /^\[sudo(: [^\]]{1,40})?\] /.exec(text);
  if (tag) {
    const words = text
      .slice(tag[0].length)
      .toLowerCase()
      .split(/[\s:："'“”„«»]+/)
      .filter(Boolean);
    // It names whose password it wants. Another name means that ours would be the wrong one.
    if (user && (words.includes(plain(user)) || words.includes(user.toLowerCase()))) return "sure";
    // The version written in Rust, as on newer Ubuntu, names nobody. After an `ssh` to another server that can be
    // somebody else, so the user has to look.
    return tag[1] && words.length === 1 ? "maybe" : null;
  }
  // macOS and some others just say "Password:", which many programs do.
  return /^password:$/i.test(text) && /(^|[\s$#%>;&|])sudo\s/.test(before) ? "maybe" : null;
}

/** Any other question on the line of the cursor, such as `Password:` or `Enter passphrase for key:`. */
export const isQuestion = (line: string) => /[:：?]\s*$/.test(line);

/** Remembers what was typed since the last Enter, since a half-typed password must not be mixed with ours. */
export class Typed {
  private since = 0;
  private entered = Number.NEGATIVE_INFINITY;
  private used = false;

  /** `answering`: the text goes to a question of `sudo`, so Enter ends an answer and starts no command. */
  add(text: string, answering = false, now = Date.now()) {
    for (const c of text) {
      if (c === "\r" || c === "\n") {
        this.since = 0;
        this.entered = answering ? Number.NEGATIVE_INFINITY : now;
        if (!answering) this.used = false;
      } else if (c === "\x7f" || c === "\b") this.since = Math.max(0, this.since - 1);
      else if (c === "\x03" || c === "\x15") this.since = 0;
      else this.since++;
    }
  }

  /** After one try the password is either right or wrong. Repeating it would only lock the account. */
  use() {
    this.used = true;
  }

  get clean() {
    return !this.used && this.since === 0;
  }

  fresh(now = Date.now()) {
    return this.clean && now - this.entered < FRESH * 1000;
  }
}
