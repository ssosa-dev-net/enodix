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
  view: FormView | "tab" | null;
}

/** The view tabs that ask before they close over a form not saved. There is
 * one tab of each. */
const FORM_VIEWS = ["platforms", "highlights", "neighbours", "checks"] as const;
export type FormView = (typeof FORM_VIEWS)[number];

/** Whether the tab of `view` asks so. */
export function asksOverItsForm(view: string): view is FormView {
  return (FORM_VIEWS as readonly string[]).includes(view);
}

const open = new Set<Form>();

/**
 * This component's form closes with the workspace it is for. `words` names
 * it as the notice does (`“Edit admin” in Logins`), or is null
 * while none is open. `unsaved`: whether something typed in it is not saved,
 * which closing the main window and a switch ask about; `view`: the tab it
 * fills, which opening a layout asks about too, and the tab itself as it is
 * closed (`"tab"`: any other tab, which closes without asking). Call during
 * component setup.
 */
export function closesWithWorkspace(
  words: Words,
  unsaved: () => boolean = () => false,
  view: FormView | "tab" | null = null,
) {
  const form = { words, unsaved, view };
  open.add(form);
  onDestroy(() => open.delete(form));
}

/** The forms open now, as the notice names them. */
export function openForms(): string[] {
  return [...open].flatMap(({ words }) => words() ?? []);
}

const named = (forms: Form[]) =>
  forms.flatMap(({ words, unsaved }) => (unsaved() ? (words() ?? []) : []));

/** Those of them with something typed that is not saved. */
export function unsavedForms(): string[] {
  return named([...open]);
}

/** The form in the tab of `view`, if something typed in it is not saved. */
export function unsavedFormIn(view: string): string | null {
  for (const form of open)
    if (form.view === view && form.unsaved()) return form.words();
  return null;
}

/** Those of the unsaved forms that fill a tab. */
export function unsavedFormsInTabs(): string[] {
  return named([...open].filter(({ view }) => view !== null));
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
