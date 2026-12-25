// The keyboard while a dialog or a question is open over the whole window
// (#628). One can open over another: closing the window asks over a form
// (ConfirmQuit), an edit asks about comments over the dialog it was made in
// (ConfirmLostComments), and one can come of an answer that was slow. The
// newest is the topmost, whichever it is, and Escape is for it alone,
// whatever has the focus. As it closes, the focus goes back to what had it
// when it opened.
//
// The element with the action fills the window.

import type { Action } from "svelte/action";
import { keysFree, keysNow, type KeysBefore } from "./keys";

interface Over {
  node: HTMLElement;
  /** What had the keyboard before it. */
  keys: KeysBefore;
}

/** Those open now, the newest last. */
const open: Over[] = [];

/** The newest's place starts here, over every menu and notice of the window
 * and under the smoke test's banner. */
const LOWEST = 100;

/** Whether a key is ignored until it is pressed again: one that is still
 * held after it opened or answered a dialog would act on what has the
 * keyboard now (the next question, a terminal). */
let held = false;

if (typeof window !== "undefined") {
  window.addEventListener(
    "keydown",
    (event) => {
      if (!event.repeat) held = false;
      if (!held) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    },
    true,
  );
}

/** For what closes on a key without this action: held on, that key does not
 * act on what gets the keyboard. */
export function ignoreHeld() {
  held = true;
}

/** Whether any dialog or question is open over the window. */
export function anyOver(): boolean {
  return open.length > 0;
}

/** Whether a dialog or question lies over `element`, which must leave the
 * keyboard alone then. */
export function covered(element: Element): boolean {
  const newest = open.at(-1);
  return newest !== undefined && !newest.node.contains(element);
}

/** Focuses `element` of a card, a question or a view in a pane, unless a dialog
 * lies over it: it may come by itself (a device asks for a login) or late,
 * while the user types in that dialog, a master password say. */
export function focusUncovered(
  element: HTMLElement | null | undefined,
  options?: FocusOptions,
) {
  if (element && !covered(element)) element.focus(options);
}

/** For a form or question over one tab, which draws and closes it itself: as
 * it closes, the keyboard goes back to what had it, or to the card that lay
 * under it in the tab (a login a device asked for meanwhile). */
export const overTab: Action<HTMLElement> = () => {
  // Before it takes the focus itself, a moment after it appears.
  const keys = keysNow();
  return {
    destroy() {
      held = true;
      // For the question that may open in its place.
      keys.leave();
      queueMicrotask(() => {
        if (!anyOver()) keys.giveBack();
      });
    },
  };
};

/** For a dialog or question over the window; `onescape` is what Escape does.
 * null: it is not over the window this time, and nothing is done. */
export const overWindow: Action<HTMLElement, (() => void) | null> = (
  node,
  onescape,
) => {
  if (!onescape) return;
  let escape = onescape;
  // Before the dialog itself takes the focus, which it does as it mounts.
  const over: Over = { node, keys: keysNow() };
  const under = open.at(-1);
  node.style.zIndex = String(
    under ? Number(under.node.style.zIndex) + 1 : LOWEST,
  );
  open.push(over);
  held = true;

  // Caught before anything under it sees the key.
  function onkeydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || open.at(-1) !== over) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    escape();
  }
  window.addEventListener("keydown", onkeydown, true);

  return {
    update(next) {
      if (next) escape = next;
    },
    destroy() {
      window.removeEventListener("keydown", onkeydown, true);
      const at = open.indexOf(over);
      open.splice(at, 1);
      const above = open[at];
      if (above) {
        // It answered late, under a newer one, which has the keyboard, and
        // gives it back to what had it before both.
        above.keys.before(over.keys);
        return;
      }
      held = true;
      over.keys.leave();
      const newest = open.at(-1);
      const giveBack = () => {
        if (open.at(-1) === newest) over.keys.giveBack();
      };
      // Once what opens in its place has taken the focus, if it does.
      queueMicrotask(() => {
        giveBack();
        // A button that is off while its form waits for the answer can take
        // it only once the form has it.
        if (keysFree()) setTimeout(giveBack);
      });
    },
  };
};
