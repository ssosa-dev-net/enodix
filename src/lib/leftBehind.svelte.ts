// What a switch to another workspace closes (#518). A form, a question or a
// closed tab made for the workspace left names its hosts, its profiles and
// its secrets, and the one opened can have the same names for others: the
// window closes them with the workspace, and a notice says which and why
// (LeftBehindNotice.svelte). The core refuses what slips through.

import { onDestroy } from "svelte";
import type { WorkspaceRoot } from "./madeFor";

type Words = () => string | null;

interface Form {
  words: Words;
  /** Whether closing it loses what was typed. */
  unsaved: () => boolean;
}

const open = new Set<Form>();

/**
 * This component's form closes with the workspace it is for. `words` names
 * it as the notice does (`“Edit admin” in Credentials`), or is null
 * while none is open. `unsaved`: whether something typed in it is not saved,
 * which closing the main window asks about. Call during component setup.
 */
export function closesWithWorkspace(
  words: Words,
  unsaved: () => boolean = () => false,
) {
  const form = { words, unsaved };
  open.add(form);
  onDestroy(() => open.delete(form));
}

/** The forms open now, as the notice names them. */
export function openForms(): string[] {
  return [...open].flatMap(({ words }) => words() ?? []);
}

/** Those of them with something typed that is not saved. */
export function unsavedForms(): string[] {
  return [...open].flatMap(({ words, unsaved }) =>
    unsaved() ? (words() ?? []) : [],
  );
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
