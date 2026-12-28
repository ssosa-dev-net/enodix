// Key bindings (#24): the window's shortcuts the user can move, and keys
// that send a snippet. The core keeps and checks them
// (`enodix_core::preferences`); this turns a key press into the same written
// chord (`Ctrl+Shift+K`) so the two can be compared.

import type { FontZoom } from "./preferences.svelte";

export interface ShortcutAction {
  id: string;
  name: string;
  /** The key it has unless the user moved it. */
  chord: string;
  /** A user's own binding on its default key (a snippet's or another
   * action's) wins, and the action is then left without a key: a default
   * added later never takes a key from what the user already set. */
  yields?: true;
}

/** In the core's order (`SHORTCUT_ACTIONS`): on a clash the first keeps
 * the key. */
export const SHORTCUT_ACTIONS: ShortcutAction[] = [
  {
    id: "quick-open",
    name: "Search hosts, snippets and commands",
    chord: "Ctrl+K",
  },
  { id: "switch-tab", name: "Switch workspace", chord: "Ctrl+Shift+O" },
  { id: "close-tab", name: "Close tab", chord: "Ctrl+Shift+W" },
  {
    id: "toggle-group",
    name: "Join or leave the multi-send group",
    chord: "Ctrl+Shift+M",
  },
  {
    id: "open-in-window",
    name: "Open tab in its own window",
    chord: "Ctrl+Shift+N",
  },
  {
    id: "toggle-side-view",
    name: "Fold or show the side view",
    chord: "Ctrl+Shift+B",
  },
  { id: "preferences", name: "Settings", chord: "Ctrl+," },
  { id: "edit-host", name: "Edit the selected host", chord: "Ctrl+Shift+E" },
  { id: "details", name: "Details of the selection", chord: "Ctrl+Shift+D" },
  {
    id: "command-window",
    name: "Open or close the command window",
    chord: "Ctrl+Shift+Y",
    yields: true,
  },
  {
    id: "send-next-key",
    name: "Send the next key as it is",
    chord: "Ctrl+Shift+Q",
    yields: true,
  },
];

/** What a mapped key does (`KeyAction` in the core, `keymap.rs`). */
export type KeyAction =
  | { kind: "send"; text: string }
  | { kind: "snippet"; name: string }
  | { kind: "break" }
  | { kind: "action"; id: string };

/** A mapping as the core settled it: what a string types, and why an entry
 * is not in force (`problem`). */
export interface ResolvedKey {
  chunks: string[];
  /** A text with a line break and other text (one command and its Enter
   * too, #341): sent as a paste, never typed. Its breaks are LF. */
  paste: string | null;
  /** The text's bytes once its escapes are read (what the limit counts). */
  bytes: number;
  problem: string | null;
}

/** The mappings in force: those the core found no problem with. */
export function activeKeys(
  keymap: Record<string, KeyAction>,
  resolved: Record<string, ResolvedKey>,
): Record<string, KeyAction> {
  return Object.fromEntries(
    Object.entries(keymap).filter(
      ([chord]) => resolved[chord] !== undefined && !resolved[chord].problem,
    ),
  );
}

/**
 * The mapping a press runs, with the chord it was found by, or null. The
 * printed key wins, then the key's place, like the other bindings; a key
 * the app keeps (`reserved`) is never reached through its place.
 */
export function mappedKey(
  event: KeyboardEvent,
  keymap: Record<string, KeyAction>,
  resolved: Record<string, ResolvedKey>,
  reserved: string[] = [],
): { chord: string; action: KeyAction; chunks: string[] } | null {
  for (const chord of chordsOf(event)) {
    const action = keymap[chord];
    const found = resolved[chord];
    if (action !== undefined && found && !found.problem) {
      return { chord, action, chunks: found.chunks };
    }
    if (reserved.includes(chord)) break;
  }
  return null;
}

// "Send the next key as it is" (#101): the window marks the press that
// follows, and the terminal leaves a marked press to xterm.js (so Ctrl+V is
// ^V and Ctrl+C is ^C, not paste and copy).
const rawKeys = new WeakSet<KeyboardEvent>();

export function markRawKey(event: KeyboardEvent) {
  rawKeys.add(event);
}

export function isRawKey(event: KeyboardEvent): boolean {
  return rawKeys.has(event);
}

/** A press of a modifier key alone: it does not end "send the next key as
 * it is", which waits for the key the modifiers are for. */
export function isModifierKey(event: KeyboardEvent): boolean {
  return [
    "Shift",
    "Control",
    "Alt",
    "AltGraph",
    "Meta",
    "OS",
    "CapsLock",
    "NumLock",
    "ScrollLock",
    "Fn",
    "Dead",
  ].includes(event.key);
}

const CODE_KEYS: Record<string, string> = {
  Comma: ",",
  Period: ".",
  Slash: "/",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Minus: "-",
  Equal: "=",
  Backquote: "`",
};

const NAMED_KEYS = [
  "Tab",
  "PageUp",
  "PageDown",
  "Home",
  "End",
  "Insert",
  "Delete",
];

const PRINTED_PUNCTUATION = ",./;'[]\\-=`+";

/** The key a press prints on the user's layout (`W`, `7`, `,`), or null when
 * it prints none we name (a Cyrillic letter, a shifted symbol, a dead key). */
function printedKey(event: KeyboardEvent): string | null {
  const key = event.key;
  if (key.length !== 1) return null;
  if (/^[a-zA-Z0-9]$/.test(key)) return key.toUpperCase();
  return PRINTED_PUNCTUATION.includes(key) ? key : null;
}

/** The key where the press sits, as on a QWERTY keyboard. */
function positionKey(event: KeyboardEvent): string | null {
  if (/^Key[A-Z]$/.test(event.code)) return event.code.slice(3);
  if (/^Digit[0-9]$/.test(event.code)) return event.code.slice(5);
  return CODE_KEYS[event.code] ?? null;
}

/** Whether a press is the letter `name` for what the terminal does with it
 * (copy, paste, search): the key that prints it on the user's layout, and
 * only when the press prints no Latin letter, the key at that position. The
 * app's own shortcuts go by the same rule, so a press is one or the other. */
export function typedLetter(event: KeyboardEvent, name: string): boolean {
  const upper = name.toUpperCase();
  if (/^[a-zA-Z]$/.test(event.key)) return event.key.toUpperCase() === upper;
  return event.code === `Key${upper}`;
}

/**
 * The chords a key press can be, in the written form the core keeps, best
 * first; empty for a press that is no chord the core accepts (a modifier
 * alone, plain typing, the Windows key). The first is the key that prints the
 * letter on the user's layout (AZERTY's W, Dvorak's K); the second, when it
 * differs, is the key at that position on a QWERTY keyboard, which is how
 * the shortcuts also answered before they could be moved.
 */
export function chordsOf(event: KeyboardEvent): string[] {
  if (event.metaKey) return [];
  const keys: string[] = [];
  const functionKey = /^F([1-9]|1[0-9]|2[0-4])$/.test(event.key);
  if (functionKey) keys.push(event.key);
  else if (event.key === " ") keys.push("Space");
  else if (NAMED_KEYS.includes(event.key)) keys.push(event.key);
  else {
    for (const key of [printedKey(event), positionKey(event)]) {
      if (key !== null && !keys.includes(key)) keys.push(key);
    }
  }
  if (!event.ctrlKey && !event.altKey && !functionKey) return [];
  return keys.map((key) =>
    [
      event.ctrlKey ? "Ctrl" : "",
      event.altKey ? "Alt" : "",
      event.shiftKey ? "Shift" : "",
      key,
    ]
      .filter(Boolean)
      .join("+"),
  );
}

/** The chord to record for a press: the one it will later be matched by
 * first, the printed key. */
export function chordOf(event: KeyboardEvent): string | null {
  return chordsOf(event)[0] ?? null;
}

/** What a press is bound to: an action or a snippet, or neither. The printed
 * key wins; the key's position is tried only when the printed chord is bound
 * to nothing and is not one the app keeps (`reserved`), so one press never
 * runs two things, and copy and paste stay where the user sees them. */
export function bindingOf(
  event: KeyboardEvent,
  moved: Record<string, string>,
  snippetKeys: Record<string, string>,
  reserved: string[],
  mapped: Record<string, unknown> = {},
): { action: string | null; snippet: string | null } {
  for (const chord of chordsOf(event)) {
    const action = actionFor(chord, moved, snippetKeys, mapped);
    const snippet = snippetKeys[chord] ?? null;
    if (action !== null || snippet !== null) return { action, snippet };
    if (reserved.includes(chord)) break;
  }
  return { action: null, snippet: null };
}

/** The action a chord runs now: the first in `SHORTCUT_ACTIONS` order whose
 * key (moved or default) it is. */
export function actionFor(
  chord: string,
  moved: Record<string, string>,
  snippetKeys: Record<string, string> = {},
  mapped: Record<string, unknown> = {},
): string | null {
  for (const action of SHORTCUT_ACTIONS) {
    if (chordFor(action.id, moved, snippetKeys, mapped) === chord)
      return action.id;
  }
  return null;
}

/** The key an action has now: its own if the user moved it, else its
 * default, which an action that yields gives up (empty) when the user's
 * snippet key or another moved action has it, and any action when a mapping
 * in force (`mapped`) has it. */
export function chordFor(
  id: string,
  moved: Record<string, string>,
  snippetKeys: Record<string, string> = {},
  mapped: Record<string, unknown> = {},
): string {
  if (moved[id] !== undefined) return moved[id];
  const action = SHORTCUT_ACTIONS.find((each) => each.id === id);
  if (!action) return "";
  // A mapping in force is the user's own key, which wins over any default.
  if (mapped[action.chord] !== undefined) return "";
  if (
    action.yields &&
    (snippetKeys[action.chord] !== undefined ||
      Object.entries(moved).some(
        ([other, chord]) => other !== id && chord === action.chord,
      ))
  )
    return "";
  return action.chord;
}

/** Ctrl, with neither Alt nor the Windows key: what the fixed keys need. */
const withCtrl = (event: KeyboardEvent) =>
  event.ctrlKey && !event.altKey && !event.metaKey;

/** The terminal font size a press asks for: Ctrl+= (or Ctrl++), Ctrl+-,
 * Ctrl+0; null for any other. */
export function zoomKey(event: KeyboardEvent): FontZoom | null {
  if (!withCtrl(event)) return null;
  const { code, key } = event;
  if (code === "Equal" || code === "NumpadAdd" || key === "+" || key === "=")
    return "in";
  if (event.shiftKey) return null;
  if (code === "Minus" || code === "NumpadSubtract" || key === "-")
    return "out";
  if (code === "Digit0" || code === "Numpad0") return "reset";
  return null;
}

/** The step along the tabs a press asks for: Ctrl+Tab and Ctrl+PageDown to
 * the next, Ctrl+Shift+Tab and Ctrl+PageUp to the previous; with `moves`
 * (Ctrl+Shift+PageUp/PageDown) the tab itself goes there. Null for any
 * other. */
export function tabStepKey(
  event: KeyboardEvent,
): { forward: boolean; moves: boolean } | null {
  if (!withCtrl(event)) return null;
  const { key, shiftKey } = event;
  if (key === "Tab") return { forward: !shiftKey, moves: false };
  if (key !== "PageDown" && key !== "PageUp") return null;
  return { forward: key === "PageDown", moves: shiftKey };
}
