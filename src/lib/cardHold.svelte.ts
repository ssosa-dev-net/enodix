// A question card that can follow another one at once (agent forwarding,
// each remote forward, a host key, a proxy command, an anti-idle text...)
// takes no answer for a moment after it appears (#350): the second click of
// a double-click on the card before, or a key held down on it, would land on
// the new card's button of the same place, unseen. One hold for every such
// card, so they all wait the same.

/**
 * How long a new card takes no answer, in milliseconds: Windows' default
 * double-click time, so the second click of any double-click on the card
 * before it falls inside the hold.
 */
export const CARD_HOLD_MS = 500;

/**
 * The hold of a card, started as its component is created (call it in the
 * component's script): `held` is true for {@link CARD_HOLD_MS}. A new
 * question needs a new component (`{#key}`), which holds again.
 */
export function cardHold(): { readonly held: boolean } {
  let held = $state(true);
  $effect(() => {
    const timer = setTimeout(() => (held = false), CARD_HOLD_MS);
    return () => clearTimeout(timer);
  });
  return {
    get held() {
      return held;
    },
  };
}
