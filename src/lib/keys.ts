// Who may give a terminal the keyboard a moment later (#141).
//
// The window hands a terminal the keys some time after the user asked: a
// tab clicked is shown once the core's layout answer comes back, a session
// opens after its login, a snippet's terminal gets them back after its
// lines were filled in. On a busy computer that moment can come after the
// user has already put the keyboard somewhere else (clicked another pane
// and typed), and the keys then went back to the terminal of the earlier
// request: what was typed for one device went to another.
//
// The rule: a focus scheduled for later is given only if the keyboard has
// not moved since it was asked for. "Moved" is any focus landing on another
// element than the one that had it (a click, the Tab key, a script's
// `focus()`) and any press of the mouse; focus given through `giveKeys`
// does not count, nor does a window getting back the focus it had. Asking
// (`askForKeys`) is done at the instant of the user's action; work that
// awaits something first takes a `keyMark()` then and asks with it after,
// which asks nothing if the keyboard moved meanwhile.

import { anyOver, covered } from "./overWindow";

/** How many times the keyboard moved (not counting `giveKeys`). */
let moves = 0;
/** `moves` when the keys were last asked for. */
let asked = 0;
/** The element the keyboard was last seen on. */
let last: EventTarget | null = null;
/** Set while `giveKeys` focuses: that move is the app's own. */
let giving = false;

if (typeof window !== "undefined") {
  window.addEventListener(
    "focusin",
    (event) => {
      if (giving) return;
      // A window getting the focus back refocuses the element it had.
      if (event.target !== last) moves += 1;
      last = event.target;
    },
    true,
  );
  // A press is the user doing something new, even on the element that has
  // the keys already (which gets no focus event).
  window.addEventListener("pointerdown", () => (moves += 1), true);
}

/** Where the keyboard stands now, for asking later (`askForKeys(mark)`). */
export function keyMark(): number {
  return moves;
}

/**
 * Asks that the window's active terminal take the keys (given by
 * `giveKeys` when it is shown or opens). With `mark`, only if the keyboard
 * has not moved since that mark was taken; returns whether it asked.
 */
export function askForKeys(mark: number = moves): boolean {
  if (mark !== moves) return false;
  asked = moves;
  return true;
}

/** Whether the keys were asked for and have not moved since. */
export function keysAsked(): boolean {
  return asked === moves;
}

/** Whether the focus now landing is `giveKeys`'s (the layout shown already
 * says where it goes), not a move of the keyboard. */
export function givingKeys(): boolean {
  return giving;
}

/** Focuses `target` as a move of the app's own. */
function focus(target: { focus(): void }) {
  giving = true;
  try {
    target.focus();
  } finally {
    giving = false;
  }
  last = document.activeElement;
}

/** Whether nothing has the keyboard. */
export function keysFree(): boolean {
  const at = document.activeElement;
  return at === null || at === document.body;
}

/** What had the keyboard as something closed that opens another in its place,
 * and `moves` then. */
let left: { by: (Element | null)[]; moves: number } | null = null;

/** What had the keyboard before a dialog took it (`keysNow`). */
export interface KeysBefore {
  /** Gives the keyboard back to it (no move of the user's), unless it is
   * somewhere: the user or the app put it there meanwhile. */
  giveBack(): void;
  /** For what closes before what was chosen in it opens (the palette, say):
   * a dialog that opens next gives the keyboard back to what had it before
   * this. */
  leave(): void;
  /** What had the keyboard here may close meanwhile: it goes back to what
   * had it before `lower` then. */
  before(lower: KeysBefore): void;
  /** Those that may get it, the first that is still there. */
  readonly had: readonly (Element | null)[];
}

/** Remembers what has the keyboard now, before a dialog takes it. */
export function keysNow(): KeysBefore {
  const had =
    keysFree() && left?.moves === moves
      ? [...left.by]
      : [document.activeElement];
  return {
    had,
    giveBack() {
      if (!keysFree()) return;
      const back = had.find(
        (each) => each?.isConnected && each !== document.body,
      );
      const to = back ? (cardOver(back) ?? back) : waitingCard();
      if (to instanceof HTMLElement) focus(to);
    },
    leave() {
      left = { by: [...had], moves };
    },
    before(lower) {
      had.push(...lower.had);
    },
  };
}

/** A tab's place in the window; a card over its terminal is in it too. */
const TAB = ".slot[data-tab]";
/** Where a key pressed by someone typing goes. */
const TYPED_IN =
  "textarea, select, [contenteditable], input:not([type=button], [type=submit], [type=checkbox], [type=radio])";

/** Whether the user is typing, or answering or choosing something, somewhere
 * else than in the tab `tab`, or in a question that lies over `card` in it (a
 * snippet's variables): the later one on the page is the upper one. */
function busyElsewhere(tab: HTMLElement, card: HTMLElement): boolean {
  const at = document.activeElement;
  if (at === null || at === document.body) return false;
  if (tab.contains(at)) {
    const over = at.closest(".overlay, [role$=dialog]");
    return (
      over !== null &&
      !over.contains(card) &&
      (card.compareDocumentPosition(over) &
        Node.DOCUMENT_POSITION_FOLLOWING) !==
        0
    );
  }
  const active = "active" in tab.dataset || "viewActive" in tab.dataset;
  if (active && keysAsked()) return false;
  // A question of the window over another pane is in no tab.
  return (
    at.matches(TYPED_IN) || !!at.closest(`${TAB}, [role$=dialog], [role=menu]`)
  );
}

/**
 * Gives the keyboard to `element` of a card that comes by itself in a tab: a
 * device asks for a login as it connects, or connects again. What the user
 * types goes on to where they type it: a dialog over the window (#628),
 * another tab or a field (#653), unless they asked for this tab and have not
 * moved since, and a question over the card (#656). The card then has it when its tab would get it next.
 */
export function giveToCard(
  element: HTMLElement | null | undefined,
  options?: FocusOptions,
) {
  if (!element) return;
  const tab = element.closest<HTMLElement>(TAB);
  if (!covered(element) && !(tab && busyElsewhere(tab, element)))
    element.focus(options);
  // Nor could it while its tab is out of sight.
  element.dataset.cardKeys = "";
}

/** A card's `onfocusin`: coming back to its tab, the field that was left has
 * the keyboard, not the first one. A password would show in that of a
 * username. */
export function markField(event: FocusEvent) {
  const { target, currentTarget } = event;
  if (!(target instanceof HTMLInputElement) || target.type === "checkbox")
    return;
  const marked = (currentTarget as Element).querySelectorAll<HTMLElement>(
    "[data-card-keys]",
  );
  for (const each of marked) delete each.dataset.cardKeys;
  target.dataset.cardKeys = "";
}

const cardIn = (tab: Element | null): HTMLElement | null =>
  [...(tab?.querySelectorAll<HTMLElement>("[data-card-keys]") ?? [])].at(-1) ??
  null;

/** What takes the keyboard of the card that lies over `element` in its tab, a
 * terminal say, if one does: the topmost, the last on the page. The search of
 * a terminal lies over its cards. */
export function cardOver(element: Element): HTMLElement | null {
  return element.closest(".overlay, [role$=dialog], [role=search]")
    ? null
    : cardIn(element.closest(TAB));
}

/** That of the card in the tab the active pane shows, if one waits; none
 * under a dialog that is still open, which takes the keyboard itself. */
const waitingCard = () =>
  anyOver()
    ? null
    : cardIn(
        document.querySelector(`${TAB}[data-active], ${TAB}[data-view-active]`),
      );

/** Whether the keyboard is in a question over the tab that `element` is of:
 * its own, or one the window drew (closing this tab). One in another tab does
 * not count: the user left it there. */
export function questionHasKeys(element: Element): boolean {
  const question = document.activeElement?.closest("[role=dialog]");
  const tab = question?.closest(TAB);
  return !!question && (!tab || tab.contains(element));
}

/**
 * Gives the keyboard to `element` of a view as it appears: its tab opened a
 * moment ago, or a step or a button that had it is gone. It takes it from
 * nothing, or as its tab was asked for and the keyboard has not moved since;
 * never under a dialog, in another pane than the active one, or from a card
 * that waits in the tab.
 */
export function giveToView(element: HTMLElement | null | undefined) {
  if (!element || covered(element)) return;
  const tab = element.closest<HTMLElement>(TAB);
  if (tab && (!("viewActive" in tab.dataset) || cardIn(tab))) return;
  if (
    keysFree() ||
    (tab && !tab.contains(document.activeElement) && keysAsked())
  )
    focus(element);
}

/** Gives the keyboard to the card that waits in the view shown in the active
 * pane (Files, Port forwards, a job), as a terminal's tab does for its own. */
export function giveToWaitingCard() {
  const tab = document.querySelector(`${TAB}[data-view-active]`);
  if (!tab || tab.contains(document.activeElement) || questionHasKeys(tab))
    return;
  giveKeys(cardIn(tab));
}

/**
 * Focuses `target` if the keys were asked for and have not moved since, and
 * no dialog or question is over the window (#628); returns whether it did.
 * For every focus a terminal takes by itself later
 * (not for one given at the instant of a click or key on that terminal).
 */
export function giveKeys(target: { focus(): void } | null | undefined) {
  if (!target || !keysAsked() || anyOver()) return false;
  focus(target);
  return true;
}

/** A question's `onkeydown`: Escape answers it with `run`, and goes no
 * further (to the terminal under it, or to a dialog around it). */
export function onEscape(run: () => void) {
  return (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    run();
  };
}
