// The steps a session's recording made (#162), between Stop and the
// snippet tab that shows them as a new, unsaved snippet. A snippet tab's
// subject is the snippet's name; a recorded one's is a key of its own
// (`recorded:<n>`), naming steps kept here until the tab saves them or
// closes. Nothing is written to the workspace until Save.

import type { SnippetSteps } from "./workspace";

const PREFIX = "recorded:";

const recorded = new Map<string, SnippetSteps>();
let next = 1;

/** Keeps `steps` under a new key, the snippet tab's subject. */
export function addRecorded(steps: SnippetSteps): string {
  const key = `${PREFIX}${next++}`;
  recorded.set(key, steps);
  return key;
}

/** Whether the snippet tab `subject` is a recording's. */
export function isRecorded(subject: string | null): subject is string {
  return subject !== null && subject.startsWith(PREFIX);
}

/** The steps kept under `key`, if they still are. */
export function recordedSteps(key: string): SnippetSteps | null {
  return recorded.get(key) ?? null;
}

/** Lets go of the steps kept under `key` (saved, or the tab closed). */
export function forgetRecorded(key: string) {
  recorded.delete(key);
}
