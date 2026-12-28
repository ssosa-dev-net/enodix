// Which letter a shortcut press is (`typedLetter`), and the chords a press
// can be bound by (`chordsOf`, `bindingOf`), on the layouts users have. A
// press carries the character it prints on the user's layout (`key`) and
// where the key sits, named as on a US QWERTY keyboard (`code`).

import { describe, expect, test } from "vitest";
import {
  activeKeys,
  bindingOf,
  isModifierKey,
  isRawKey,
  mappedKey,
  markRawKey,
  type KeyAction,
  type ResolvedKey,
  chordFor,
  chordOf,
  chordsOf,
  tabStepKey,
  typedLetter,
  zoomKey,
} from "./keyBindings";

/** A press of the key at `code` printing `key`, with modifiers. */
function press(
  key: string,
  code: string,
  modifiers: { ctrl?: boolean; shift?: boolean; alt?: boolean } = {},
) {
  return new KeyboardEvent("keydown", {
    key,
    code,
    ctrlKey: modifiers.ctrl ?? false,
    shiftKey: modifiers.shift ?? false,
    altKey: modifiers.alt ?? false,
  });
}

// The keys for copy, paste and search on three layouts: the character
// printed and the position pressed.
const LAYOUTS = {
  qwerty: { c: "KeyC", v: "KeyV", f: "KeyF", k: "KeyK" },
  // French AZERTY: A and Q, Z and W swapped; M where QWERTY has ;.
  azerty: { c: "KeyC", v: "KeyV", f: "KeyF", k: "KeyK" },
  // Dvorak: every letter elsewhere.
  dvorak: { c: "KeyI", v: "Period", f: "KeyY", k: "KeyV" },
} as const;

describe("typedLetter", () => {
  for (const [layout, keys] of Object.entries(LAYOUTS)) {
    test(`on ${layout}, each letter is the key that prints it`, () => {
      for (const [letter, code] of Object.entries(keys)) {
        expect(typedLetter(press(letter, code, { ctrl: true }), letter)).toBe(
          true,
        );
        // Shifted, the key prints the capital.
        expect(
          typedLetter(
            press(letter.toUpperCase(), code, { ctrl: true, shift: true }),
            letter,
          ),
        ).toBe(true);
      }
    });
  }

  test("on AZERTY, the key where QWERTY has W is Z, not W", () => {
    expect(typedLetter(press("z", "KeyW"), "w")).toBe(false);
    expect(typedLetter(press("z", "KeyW"), "z")).toBe(true);
    expect(typedLetter(press("a", "KeyQ"), "q")).toBe(false);
    expect(typedLetter(press("a", "KeyQ"), "a")).toBe(true);
  });

  test("on Dvorak, the key where QWERTY has V is K: Ctrl+it does not paste", () => {
    expect(typedLetter(press("k", "KeyV", { ctrl: true }), "v")).toBe(false);
    // And Ctrl+the key printing V does, wherever it is.
    expect(typedLetter(press("v", "Period", { ctrl: true }), "v")).toBe(true);
    // The key where QWERTY has C prints J.
    expect(typedLetter(press("j", "KeyC", { ctrl: true }), "c")).toBe(false);
  });

  test("a layout printing no Latin letter goes by the key's position", () => {
    // Russian: the key where QWERTY has V prints м, C prints с.
    expect(typedLetter(press("м", "KeyV", { ctrl: true }), "v")).toBe(true);
    expect(typedLetter(press("с", "KeyC", { ctrl: true }), "c")).toBe(true);
    expect(typedLetter(press("а", "KeyF", { ctrl: true }), "v")).toBe(false);
  });

  test("a press printing a symbol goes by the key's position too", () => {
    // AZERTY prints a comma where QWERTY has M, and é on the 2 key.
    expect(typedLetter(press(",", "KeyM", { ctrl: true }), "m")).toBe(true);
    expect(typedLetter(press(",", "KeyM", { ctrl: true }), "v")).toBe(false);
    expect(typedLetter(press("é", "Digit2", { ctrl: true }), "v")).toBe(false);
  });
});

describe("chordsOf", () => {
  test("a press is the printed key first, then its QWERTY position", () => {
    expect(chordsOf(press("k", "KeyK", { ctrl: true }))).toEqual(["Ctrl+K"]);
    // Dvorak's K sits where QWERTY has V.
    expect(chordsOf(press("k", "KeyV", { ctrl: true }))).toEqual([
      "Ctrl+K",
      "Ctrl+V",
    ]);
    // AZERTY's W sits where QWERTY has Z.
    expect(chordsOf(press("W", "KeyZ", { ctrl: true, shift: true }))).toEqual([
      "Ctrl+Shift+W",
      "Ctrl+Shift+Z",
    ]);
    expect(chordOf(press("k", "KeyV", { ctrl: true }))).toBe("Ctrl+K");
  });

  test("plain typing and the Windows key are no chord; F keys are", () => {
    expect(chordsOf(press("k", "KeyK"))).toEqual([]);
    expect(chordsOf(press("K", "KeyK", { shift: true }))).toEqual([]);
    expect(
      chordsOf(
        new KeyboardEvent("keydown", { key: "k", code: "KeyK", metaKey: true }),
      ),
    ).toEqual([]);
    expect(chordsOf(press("F5", "F5"))).toEqual(["F5"]);
    expect(chordsOf(press("F5", "F5", { shift: true }))).toEqual(["Shift+F5"]);
  });
});

describe("bindingOf", () => {
  const reserved = ["Ctrl+V", "Ctrl+C", "Ctrl+Shift+V", "Ctrl+Shift+C"];

  test("a key bound to a snippet sends it, on each layout", () => {
    const snippetKeys = { "Ctrl+Alt+B": "backup" };
    for (const code of ["KeyB", "KeyX", "KeyN"]) {
      // B prints from KeyB on QWERTY and AZERTY, KeyN on Dvorak; KeyX
      // stands for any layout putting it elsewhere.
      expect(
        bindingOf(
          press("b", code, { ctrl: true, alt: true }),
          {},
          snippetKeys,
          reserved,
        ),
      ).toEqual({ action: null, snippet: "backup" });
    }
  });

  test("the printed key wins over the position", () => {
    // Dvorak: Ctrl+K (palette) on the key where QWERTY has V (paste).
    expect(
      bindingOf(press("k", "KeyV", { ctrl: true }), {}, {}, reserved),
    ).toEqual({ action: "quick-open", snippet: null });
  });

  test("the position is not tried past a key the app keeps", () => {
    // Dvorak's V sits where QWERTY has the period: Ctrl+V is paste (kept),
    // and Ctrl+. bound to a snippet must not run as well.
    expect(
      bindingOf(
        press("v", "Period", { ctrl: true }),
        {},
        { "Ctrl+.": "show-run" },
        reserved,
      ),
    ).toEqual({ action: null, snippet: null });
  });

  test("a shortcut the user moved answers on its new key only", () => {
    const moved = { "quick-open": "Ctrl+P" };
    expect(
      bindingOf(press("p", "KeyP", { ctrl: true }), moved, {}, reserved),
    ).toEqual({ action: "quick-open", snippet: null });
    expect(
      bindingOf(press("k", "KeyK", { ctrl: true }), moved, {}, reserved),
    ).toEqual({ action: null, snippet: null });
  });
});

describe("the command window's key (#119)", () => {
  const reserved: string[] = [];
  const Y = () => press("Y", "KeyY", { ctrl: true, shift: true });

  test("is Ctrl+Shift+Y until the user binds that key to something else", () => {
    expect(bindingOf(Y(), {}, {}, reserved)).toEqual({
      action: "command-window",
      snippet: null,
    });
    // A snippet key of the user's wins, and the action has no key.
    expect(bindingOf(Y(), {}, { "Ctrl+Shift+Y": "all" }, reserved)).toEqual({
      action: null,
      snippet: "all",
    });
    // So does another action moved there.
    expect(bindingOf(Y(), { details: "Ctrl+Shift+Y" }, {}, reserved)).toEqual({
      action: "details",
      snippet: null,
    });
    expect(chordFor("command-window", { details: "Ctrl+Shift+Y" })).toBe("");
    // The user's own move of it is kept.
    expect(
      bindingOf(Y(), { "command-window": "Ctrl+Shift+U" }, {}, reserved),
    ).toEqual({ action: null, snippet: null });
  });
});

describe("Ctrl+Shift+6 (Ctrl-^)", () => {
  test("is the chord Ctrl+Shift+6 whatever it prints, so a user's binding on it wins", () => {
    for (const printed of ["^", "&", "6"]) {
      const event = press(printed, "Digit6", { ctrl: true, shift: true });
      expect(chordsOf(event)).toContain("Ctrl+Shift+6");
      expect(bindingOf(event, {}, { "Ctrl+Shift+6": "snip" }, []).snippet).toBe(
        "snip",
      );
    }
  });

  test("runs no app shortcut by default", () => {
    const event = press("^", "Digit6", { ctrl: true, shift: true });
    expect(bindingOf(event, {}, {}, [])).toEqual({
      action: null,
      snippet: null,
    });
  });
});

// The keymap (#101): a press finds its mapping by the chord, only where the
// core found no problem with the entry.
describe("the keymap", () => {
  const keymap: Record<string, KeyAction> = {
    F5: { kind: "send", text: "show version" },
    "Ctrl+Alt+B": { kind: "break" },
    "Ctrl+V": { kind: "send", text: "^V" },
    "Ctrl+K": { kind: "send", text: "^K" },
  };
  const resolved: Record<string, ResolvedKey> = {
    F5: { chunks: ["show version"], paste: null, bytes: 12, problem: null },
    "Ctrl+Alt+B": { chunks: [], paste: null, bytes: 0, problem: null },
    "Ctrl+V": {
      chunks: [],
      paste: null,
      bytes: 2,
      problem: "Ctrl+V is kept by the app: it pastes",
    },
    "Ctrl+K": { chunks: ["\x0b"], paste: null, bytes: 1, problem: null },
  };

  test("a function key stands alone", () => {
    const found = mappedKey(press("F5", "F5"), keymap, resolved);
    expect(found?.chord).toBe("F5");
    expect(found?.chunks).toEqual(["show version"]);
  });

  test("a chord with Ctrl or Alt finds its mapping", () => {
    const found = mappedKey(
      press("b", "KeyB", { ctrl: true, alt: true }),
      keymap,
      resolved,
    );
    expect(found?.action).toEqual({ kind: "break" });
  });

  test("plain typing is no chord, mapped or not", () => {
    expect(mappedKey(press("a", "KeyA"), keymap, resolved)).toBeNull();
  });

  test("an entry with a problem is not in force", () => {
    expect(
      mappedKey(press("v", "KeyV", { ctrl: true }), keymap, resolved),
    ).toBeNull();
    expect(Object.keys(activeKeys(keymap, resolved)).sort()).toEqual([
      "Ctrl+Alt+B",
      "Ctrl+K",
      "F5",
    ]);
  });

  test("an entry the core has not settled yet is not in force", () => {
    expect(mappedKey(press("F5", "F5"), keymap, {})).toBeNull();
  });

  test("the printed key wins over the key's place", () => {
    // Dvorak: the key at the V position prints K.
    const found = mappedKey(
      press("k", "KeyV", { ctrl: true }),
      keymap,
      resolved,
      [],
    );
    expect(found?.chord).toBe("Ctrl+K");
  });

  test("a mapping takes the default key of an action", () => {
    expect(chordFor("quick-open", {}, {})).toBe("Ctrl+K");
    expect(chordFor("quick-open", {}, {}, { "Ctrl+K": true })).toBe("");
    // A moved action keeps its own key.
    expect(
      chordFor("quick-open", { "quick-open": "F2" }, {}, { "Ctrl+K": true }),
    ).toBe("F2");
  });

  test("send the next key has a default key that yields to the user's", () => {
    expect(chordFor("send-next-key", {}, {})).toBe("Ctrl+Shift+Q");
    expect(chordFor("send-next-key", {}, { "Ctrl+Shift+Q": "save" })).toBe("");
  });

  test("a marked press is known as raw, and a modifier alone is no key", () => {
    const event = press("v", "KeyV", { ctrl: true });
    expect(isRawKey(event)).toBe(false);
    markRawKey(event);
    expect(isRawKey(event)).toBe(true);
    expect(isModifierKey(press("Shift", "ShiftLeft", { shift: true }))).toBe(
      true,
    );
    expect(isModifierKey(press("Control", "ControlLeft", { ctrl: true }))).toBe(
      true,
    );
    expect(isModifierKey(press("v", "KeyV", { ctrl: true }))).toBe(false);
    expect(isModifierKey(press("Escape", "Escape"))).toBe(false);
  });

  test("the key for the next key as it is is found like any action's", () => {
    expect(
      bindingOf(press("Q", "KeyQ", { ctrl: true, shift: true }), {}, {}, [])
        .action,
    ).toBe("send-next-key");
  });
});

describe("the fixed keys", () => {
  const ctrl = { ctrl: true };
  const both = { ctrl: true, shift: true };

  test("zoom: by what the key prints, or where it sits", () => {
    expect(zoomKey(press("=", "Equal", ctrl))).toBe("in");
    expect(zoomKey(press("+", "Equal", both))).toBe("in");
    expect(zoomKey(press("+", "NumpadAdd", ctrl))).toBe("in");
    expect(zoomKey(press("+", "BracketRight", ctrl))).toBe("in");
    expect(zoomKey(press("-", "Minus", ctrl))).toBe("out");
    expect(zoomKey(press("-", "NumpadSubtract", ctrl))).toBe("out");
    expect(zoomKey(press("0", "Digit0", ctrl))).toBe("reset");
    expect(zoomKey(press("0", "Numpad0", ctrl))).toBe("reset");
    expect(zoomKey(press("_", "Minus", both))).toBeNull();
    expect(zoomKey(press(")", "Digit0", both))).toBeNull();
    expect(zoomKey(press("=", "Equal"))).toBeNull();
    expect(zoomKey(press("=", "Equal", { ctrl: true, alt: true }))).toBeNull();
  });

  test("tabs: a step to the next or the previous, or the tab moves", () => {
    const step = (key: string, modifiers: Parameters<typeof press>[2]) =>
      tabStepKey(press(key, key, modifiers));
    expect(step("Tab", ctrl)).toEqual({ forward: true, moves: false });
    expect(step("Tab", both)).toEqual({ forward: false, moves: false });
    expect(step("PageDown", ctrl)).toEqual({ forward: true, moves: false });
    expect(step("PageUp", ctrl)).toEqual({ forward: false, moves: false });
    expect(step("PageDown", both)).toEqual({ forward: true, moves: true });
    expect(step("PageUp", both)).toEqual({ forward: false, moves: true });
    expect(step("Tab", {})).toBeNull();
    expect(step("PageUp", { ctrl: true, alt: true })).toBeNull();
    expect(step("Home", ctrl)).toBeNull();
  });
});
