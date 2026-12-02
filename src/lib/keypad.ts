// The keypad in application keypad mode (DECKPAM, `ESC =`, #109).
//
// xterm.js tracks the mode (`terminal.modes.applicationKeypadMode`) but
// sends the keypad's plain characters either way. A device that turned the
// mode on (a VT100 menu) wants the keypad's own sequences, so while the mode
// is on the terminal sends xterm's `ESC O x` for each keypad key, as typed
// input. What each session's terminal type makes of those bytes is the
// core's (`enodix_core::keys`): a VT100 keeps them, the other types get the
// plain character back, so only the VT100 sees any difference.

/** The final byte of `ESC O x` for each keypad key (xterm's). */
const KEYPAD: Record<string, string> = {
  Numpad0: "p",
  Numpad1: "q",
  Numpad2: "r",
  Numpad3: "s",
  Numpad4: "t",
  Numpad5: "u",
  Numpad6: "v",
  Numpad7: "w",
  Numpad8: "x",
  Numpad9: "y",
  NumpadMultiply: "j",
  NumpadAdd: "k",
  NumpadComma: "l",
  NumpadSubtract: "m",
  NumpadDecimal: "n",
  NumpadDivide: "o",
  NumpadEqual: "X",
  NumpadEnter: "M",
};

/**
 * What a keypad key sends in application keypad mode, or null when the key
 * is not one of those (or is the navigation key the keypad sends with
 * NumLock off: `key` is then a name, not the character).
 */
export function applicationKeypadKey(
  event: Pick<KeyboardEvent, "code" | "key" | "ctrlKey" | "altKey" | "metaKey">,
): string | null {
  if (event.ctrlKey || event.altKey || event.metaKey) return null;
  const final = KEYPAD[event.code];
  if (!final) return null;
  if (event.code !== "NumpadEnter" && event.key.length !== 1) return null;
  return `\x1bO${final}`;
}
