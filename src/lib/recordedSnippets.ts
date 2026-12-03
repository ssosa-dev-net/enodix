// What a session's recording made (#162), between Stop and the snippet tab
// that shows it as a new, unsaved snippet. A snippet tab's subject is the
// snippet's name; a recorded one's is a key of its own (`recorded:<n>`),
// naming what is kept here until the tab saves it or closes. A subject is
// a recording's only while it is kept here, so a snippet that happens to
// be called `recorded:1` is still edited as itself. Nothing is written to
// the workspace until Save.

import type { SnippetSteps } from "./workspace";

const PREFIX = "recorded:";

/** The steps a recording made, and what the user should know about them
 * (values masked as `{{secret}}`, answers dropped). */
export interface Recorded {
  steps: SnippetSteps;
  notes: string[];
}

const recorded = new Map<string, Recorded>();
let next = 1;

/** Keeps `made` under a new key, the snippet tab's subject. */
export function addRecorded(made: Recorded): string {
  let key = `${PREFIX}${next++}`;
  while (recorded.has(key)) key = `${PREFIX}${next++}`;
  recorded.set(key, made);
  return key;
}

/** Whether the snippet tab `subject` shows a recording kept here. */
export function isRecorded(subject: string | null): subject is string {
  return subject !== null && recorded.has(subject);
}

/** Whether `subject` has the form of a recording's key (one that may be
 * gone: closed unsaved, or the app restarted). */
export function looksRecorded(subject: string | null): boolean {
  return subject !== null && subject.startsWith(PREFIX);
}

/** What is kept under `key`, if it still is. */
export function recordedOf(key: string): Recorded | null {
  return recorded.get(key) ?? null;
}

/** Lets go of what is kept under `key` (saved, or the tab closed). */
export function forgetRecorded(key: string) {
  recorded.delete(key);
}
