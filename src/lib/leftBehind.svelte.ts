// What a switch to another workspace closes (#518). A form, a question or a
// closed tab made for the workspace left names its hosts, its profiles and
// its secrets, and the one opened can have the same names for others: the
// window closes them with the workspace, and a notice says which and why
// (LeftBehindNotice.svelte). The core refuses what slips through.

import { onDestroy } from "svelte";
import type { WorkspaceRoot } from "./madeFor";

type Words = () => string | null;

const open = new Set<Words>();

/**
 * This component's form closes with the workspace it is for. `words` names
 * it as the notice does (`“Edit admin” in Credentials`), or is null
 * while none is open. Call during component setup.
 */
export function closesWithWorkspace(words: Words) {
  open.add(words);
  onDestroy(() => open.delete(words));
}

/** The forms open now, as the notice names them. */
export function openForms(): string[] {
  return [...open].flatMap((words) => words() ?? []);
}

export const leftBehind = $state<{
  /** What the last switch closed, until it is dismissed; null: nothing. */
  current: {
    /** The workspaces left and opened, by their roots. */
    left: WorkspaceRoot;
    opened: WorkspaceRoot;
    /** What closed, each as the notice names it. */
    closed: string[];
  } | null;
}>({ current: null });
