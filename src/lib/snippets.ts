// Snippets: what has to be typed for their placeholders, and typing them into terminals.

import { call } from "./bridge";
import { ask, attempt, broadcastTargets, getStore, handles, toast } from "./store";
import type { Snippet } from "./types";

/** What a snippet asks for with `{ask:Something}`. `${ask:x}` belongs to the shell. */
export const asksOf = (body: string): string[] => [
  ...new Set([...body.matchAll(/(?<!\$)\{ask:([^{}\n]+)\}/g)].map((m) => m[1].trim())),
];

/** Asks for everything that a snippet needs. `null` when someone changed their mind. */
export async function answersFor(name: string, body: string): Promise<Record<string, string> | null> {
  const answers: Record<string, string> = {};
  for (const label of asksOf(body)) {
    const answer = await ask({ title: name, confirm: "Continue", input: { label, value: "" } });
    if (answer === null) return null;
    answers[label] = answer;
  }
  return answers;
}

/** Types a snippet into a terminal, and into the others of the tab while they are joined. */
export async function typeSnippet(id: string, snippet: Pick<Snippet, "name" | "body" | "sendEnter">) {
  const answers = await answersFor(snippet.name, snippet.body);
  if (answers) {
    for (const target of broadcastTargets(id)) {
      const view = getStore().views[target];
      if (!view?.session) continue;
      const text = await attempt(() =>
        call<string>("snippet.fill", {
          session: view.session,
          body: snippet.body,
          username: view.username,
          answers,
        }),
      );
      // One that cannot be filled in is no reason to run it on the others.
      if (text === undefined) return;
      const type = handles.get(target)?.type;
      if (type) type(text + (snippet.sendEnter ? "\n" : ""));
      else toast(`${view.node.name} takes no text right now.`, "bad");
    }
  }
  handles.get(id)?.focus();
}
