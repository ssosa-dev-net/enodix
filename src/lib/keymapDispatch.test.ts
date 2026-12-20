// What the window does with a key the keymap or "send the next key as it
// is" may own (#101): the decisions `App.svelte` carries out, tried with
// key events that really come from a terminal's text box or from another
// field of the page.

import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { isRawKey, markRawKey, type KeyAction } from "./keyBindings";
import type { ResolvedKey } from "./keyBindings";
import {
  armedStep,
  dispatchMapped,
  stillArmed,
  typingElsewhere,
} from "./keymapDispatch";

const keymap: Record<string, KeyAction> = {
  F5: { kind: "send", text: "show version" },
  F12: { kind: "send", text: "reload\\r" },
  F6: { kind: "send", text: "conf t\\rreload\\r" },
  F7: { kind: "snippet", name: "backup" },
  F8: { kind: "break" },
  F9: { kind: "action", id: "details" },
  "Ctrl+Shift+Q": { kind: "action", id: "send-next-key" },
  F10: { kind: "send", text: "x\\q" },
};
const resolved: Record<string, ResolvedKey> = {
  F5: { chunks: ["show version"], paste: null, bytes: 12, problem: null },
  F12: { chunks: [], paste: "reload\n", bytes: 7, problem: null },
  F6: { chunks: [], paste: "conf t\nreload\n", bytes: 14, problem: null },
  F7: { chunks: [], paste: null, bytes: 0, problem: null },
  F8: { chunks: [], paste: null, bytes: 0, problem: null },
  F9: { chunks: [], paste: null, bytes: 0, problem: null },
  "Ctrl+Shift+Q": { chunks: [], paste: null, bytes: 0, problem: null },
  F10: { chunks: [], paste: null, bytes: 0, problem: "\\q is not an escape" },
};

let terminal: HTMLTextAreaElement;
let field: HTMLInputElement;
let page: HTMLElement;

beforeEach(() => {
  const host = document.body.appendChild(document.createElement("div"));
  host.className = "xterm";
  terminal = host.appendChild(document.createElement("textarea"));
  field = document.body.appendChild(document.createElement("input"));
  page = document.body.appendChild(document.createElement("main"));
});

afterEach(() => {
  document.body.innerHTML = "";
});

/** A press that arrived at `target`, as the window's capture handler sees it. */
function press(
  target: HTMLElement,
  key: string,
  init: KeyboardEventInit = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    code: key,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  target.dispatchEvent(event);
  return event;
}

const dispatch = (event: KeyboardEvent, connected = true) =>
  dispatchMapped(event, keymap, resolved, [], connected);

describe("a mapped key", () => {
  test("text left on the line is typed", () => {
    expect(dispatch(press(terminal, "F5"))).toEqual({
      kind: "type",
      chunks: ["show version"],
    });
  });

  // #341: one command and its Enter is a stored line, so it is pasted
  // through the gates (production, the guard, the group's one question).
  // #374, #375: with its key, for the core to find the mapping.
  test("one command and its Enter is a paste, never typed", () => {
    expect(dispatch(press(terminal, "F12"))).toEqual({
      kind: "paste",
      text: "reload\n",
      chord: "F12",
    });
  });

  test("two lines are a paste, never typed", () => {
    expect(dispatch(press(terminal, "F6"))).toEqual({
      kind: "paste",
      text: "conf t\nreload\n",
      chord: "F6",
    });
  });

  test("a snippet and Break are named for the window to run", () => {
    expect(dispatch(press(terminal, "F7"))).toEqual({
      kind: "snippet",
      name: "backup",
    });
    expect(dispatch(press(terminal, "F8"))).toEqual({ kind: "break" });
  });

  test("an app action is run whether or not a session is connected", () => {
    expect(dispatch(press(terminal, "F9"), false)).toEqual({
      kind: "action",
      id: "details",
    });
  });

  test("with no connected session the key is left alone", () => {
    for (const key of ["F5", "F6", "F7", "F8"]) {
      expect(dispatch(press(terminal, key), false)).toEqual({ kind: "pass" });
    }
  });

  test("a key pressed in a text field outside the terminal is the field's", () => {
    for (const key of ["F5", "F6", "F7", "F8"]) {
      expect(dispatch(press(field, key))).toEqual({ kind: "pass" });
    }
    expect(typingElsewhere(press(field, "F5"))).toBe(true);
    expect(typingElsewhere(press(terminal, "F5"))).toBe(false);
    // Not in a field at all: the page itself.
    expect(typingElsewhere(press(page, "F5"))).toBe(false);
    expect(dispatch(press(page, "F5")).kind).toBe("type");
  });

  test("a held key is taken and sends nothing more", () => {
    expect(dispatch(press(terminal, "F5", { repeat: true }))).toEqual({
      kind: "swallow",
    });
  });

  test("an entry with a problem is not a mapping", () => {
    expect(dispatch(press(terminal, "F10"))).toEqual({ kind: "none" });
  });

  test("a key with no mapping is the app's own", () => {
    expect(dispatch(press(terminal, "F11"))).toEqual({ kind: "none" });
    expect(dispatch(press(terminal, "a"))).toEqual({ kind: "none" });
  });
});

describe("send the next key as it is, armed on tab 3", () => {
  const step = (
    target: HTMLElement,
    key: string,
    init: KeyboardEventInit = {},
    opts: { active?: number | null; busy?: boolean; arming?: boolean } = {},
  ) =>
    armedStep(
      press(target, key, init),
      3,
      opts.active === undefined ? 3 : opts.active,
      opts.busy ?? false,
      opts.arming ?? false,
    );

  test("the next key in the terminal goes raw", () => {
    expect(step(terminal, "v", { ctrlKey: true })).toBe("raw");
    expect(step(terminal, "Escape")).toBe("raw");
  });

  test("a modifier alone keeps it armed", () => {
    for (const key of ["Shift", "Control", "Alt", "Meta", "AltGraph"]) {
      expect(step(terminal, key)).toBe("keep");
    }
  });

  test("the arming key again cancels (once), and a held one only waits", () => {
    expect(step(terminal, "Q", {}, { arming: true })).toBe("again");
    expect(step(terminal, "Q", { repeat: true }, { arming: true })).toBe(
      "swallow",
    );
  });

  test("a key outside the terminal cancels without being sent", () => {
    expect(step(field, "v", { ctrlKey: true })).toBe("cancel");
    expect(step(page, "v", { ctrlKey: true })).toBe("cancel");
  });

  test("another tab shown cancels", () => {
    expect(step(terminal, "v", {}, { active: 4 })).toBe("cancel");
    expect(stillArmed(3, 4, "connected")).toBe(false);
  });

  test("a dialog or question open cancels", () => {
    expect(step(terminal, "v", {}, { busy: true })).toBe("cancel");
    // Even the arming key: the question has the keys.
    expect(step(terminal, "Q", {}, { busy: true, arming: true })).toBe(
      "cancel",
    );
  });

  test("a session that is no longer connected ends it", () => {
    expect(stillArmed(3, 3, "connected")).toBe(true);
    expect(stillArmed(3, 3, "closed")).toBe(false);
    expect(stillArmed(3, 3, undefined)).toBe(false);
    expect(stillArmed(3, null, "connected")).toBe(false);
  });

  test("a raw mark is on that press only", () => {
    const first = press(terminal, "v", { ctrlKey: true });
    markRawKey(first);
    expect(isRawKey(first)).toBe(true);
    expect(isRawKey(press(terminal, "v", { ctrlKey: true }))).toBe(false);
  });
});
