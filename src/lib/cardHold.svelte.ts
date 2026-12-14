// A question card that can follow another one at once (agent forwarding,
// each remote forward, a host key, a proxy command, an anti-idle text...)
// takes an answer only from a press the user made on it, once it was there
// to be read (#350): the second click of a double-click on the card before,
// or a key held down on it, would land on the new card's button of the same
// place, unseen. One guard for every such card, so they all behave the same.
//
// - For CARD_HOLD_MS after it appears, the card takes nothing (its buttons
//   are disabled while `held`).
// - After that, a mouse click acts only if its button went down on this
//   card after the hold, as the first click of its run (`detail` 1): the
//   second click of a double-click never acts, whatever the system's
//   double-click time.
// - A key acts only if it went down after the hold: a key repeat, or a key
//   held since before (Enter on the card before, say), does nothing.

import type { Attachment } from "svelte/attachments";

/**
 * How long a new card takes no answer at all, in milliseconds: Windows'
 * default double-click time.
 */
export const CARD_HOLD_MS = 500;

/** A card's guard: see the module's comment. */
export interface CardHold {
  /** True for {@link CARD_HOLD_MS} after the card appeared. */
  readonly held: boolean;
  /** Put on the card's root (`{@attach hold.guard}`). */
  readonly guard: Attachment<HTMLElement>;
}

/**
 * The guard of a card, started as its component is created (call it in the
 * component's script). A new question needs a new component (`{#key}`),
 * which starts again.
 */
export function cardHold(): CardHold {
  let held = $state(true);
  $effect(() => {
    const timer = setTimeout(() => (held = false), CARD_HOLD_MS);
    return () => clearTimeout(timer);
  });

  const guard: Attachment<HTMLElement> = (card) => {
    /** Whether the mouse button now down went down on the card, after the
     * hold, as the first click of its run. */
    let pressed = false;
    /** Keys that went down before the hold ended, or were refused, and
     * are not up yet. */
    const early = new Set<string>();

    const stop = (event: Event) => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    const mousedown = (event: MouseEvent) => {
      pressed =
        !held && event.detail <= 1 && card.contains(event.target as Node);
    };
    const click = (event: MouseEvent) => {
      if (!card.contains(event.target as Node)) return;
      // `detail` 0: a click from the keyboard (guarded on keydown) or a
      // program's.
      if (event.detail > 0 && !pressed) stop(event);
      pressed = false;
    };
    const keydown = (event: KeyboardEvent) => {
      if (held || event.repeat) early.add(event.code || event.key);
      if (!card.contains(event.target as Node)) return;
      if (held || event.repeat || early.has(event.code || event.key)) {
        stop(event);
      }
    };
    const keyup = (event: KeyboardEvent) => {
      const key = event.code || event.key;
      // A space bar's click comes on its release.
      if (early.delete(key) && card.contains(event.target as Node)) {
        stop(event);
      }
    };
    // On the window, capturing: keys and presses that began before the
    // card had the focus count too.
    const options = { capture: true };
    window.addEventListener("mousedown", mousedown, options);
    window.addEventListener("click", click, options);
    window.addEventListener("keydown", keydown, options);
    window.addEventListener("keyup", keyup, options);
    return () => {
      window.removeEventListener("mousedown", mousedown, options);
      window.removeEventListener("click", click, options);
      window.removeEventListener("keydown", keydown, options);
      window.removeEventListener("keyup", keyup, options);
    };
  };

  return {
    get held() {
      return held;
    },
    guard,
  };
}
