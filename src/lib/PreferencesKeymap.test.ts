// The keymap editor in Preferences (#101): record a key, choose what it
// sends, see why an entry is not in force. What a mapping means is the
// core's (`tests/user_keymap.rs`); this checks what the editor asks of it
// and what it shows of the core's answer.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import PreferencesView from "./PreferencesView.svelte";
import { preferences, reservedKeys } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  // The core's answer is what it was sent (these entries need no changes).
  shell.answer("preferences_save", (args) => args.preferences);
  preferences.current.keymap = {};
  preferences.current.keymapResolved = {};
  reservedKeys.list = [{ chord: "Ctrl+V", what: "pastes" }];
  component = mount(PreferencesView, { target: document.body });
  flushSync();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function field(name: string) {
  return document.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
}

function press(name: string, init: KeyboardEventInit) {
  field(name).dispatchEvent(
    new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }),
  );
  flushSync();
}

async function fill(name: string, value: string) {
  const input = field(name);
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

const add = () =>
  document.querySelector<HTMLButtonElement>("[data-keymap-add]")!;

describe("the keymap editor", () => {
  test("a recorded function key and a text make a mapping", async () => {
    press("preference-new-keymap-key", { key: "F5", code: "F5" });
    expect(field("preference-new-keymap-key").value).toBe("F5");
    expect(add().disabled).toBe(true);

    await fill("preference-new-keymap-text", "show version\\r");
    expect(add().disabled).toBe(false);
    add().click();
    await settle();

    const saved = shell.called("preferences_save").at(-1)!.args.preferences as {
      keymap: unknown;
    };
    expect(saved.keymap).toEqual({
      F5: { kind: "send", text: "show version\\r" },
    });
  });

  test("Break needs no text", async () => {
    press("preference-new-keymap-key", {
      key: "b",
      code: "KeyB",
      ctrlKey: true,
      altKey: true,
    });
    const kind = field(
      "preference-new-keymap-kind",
    ) as unknown as HTMLSelectElement;
    kind.value = "break";
    kind.dispatchEvent(new Event("change", { bubbles: true }));
    flushSync();
    expect(add().disabled).toBe(false);
    add().click();
    await settle();

    const saved = shell.called("preferences_save").at(-1)!.args.preferences as {
      keymap: unknown;
    };
    expect(saved.keymap).toEqual({ "Ctrl+Alt+B": { kind: "break" } });
  });

  test("a key the app keeps is refused with its reason", () => {
    press("preference-new-keymap-key", {
      key: "v",
      code: "KeyV",
      ctrlKey: true,
    });
    expect(field("preference-new-keymap-key").value).toBe("");
    expect(document.querySelector("[data-key-refused]")?.textContent).toContain(
      "Ctrl+V is kept by the app",
    );
  });

  test("a key that is the default of an action says it takes it", () => {
    press("preference-new-keymap-key", {
      key: "k",
      code: "KeyK",
      ctrlKey: true,
    });
    expect(
      document.querySelector("[data-keymap-clash]")?.textContent,
    ).toContain("Takes the key of Search hosts");
  });

  test("an entry the core does not put in force shows why, and stays", () => {
    preferences.current.keymap = { F5: { kind: "send", text: "x\\q" } };
    preferences.current.keymapResolved = {
      F5: {
        chunks: [],
        paste: null,
        bytes: 0,
        problem: "\\q is not an escape",
      },
    };
    flushSync();

    const row = document.querySelector("[data-keymap-row='F5']")!;
    expect(row.querySelector("[data-keymap-problem]")?.textContent).toContain(
      "Not in force: \\q is not an escape",
    );
    expect(row.querySelector<HTMLInputElement>("input")!.value).toBe("x\\q");
  });

  // #341: the size is of the text as written (what the limit counts), not
  // of the text to paste, whose line breaks the core rewrites.
  test("an entry shows the bytes the core counted for its text", () => {
    preferences.current.keymap = { F5: { kind: "send", text: "a\\r\\n" } };
    preferences.current.keymapResolved = {
      F5: { chunks: [], paste: "a\n", bytes: 3, problem: null },
    };
    flushSync();

    const row = document.querySelector("[data-keymap-row='F5']")!;
    expect(row.textContent).toContain("3 bytes");
  });

  test("Remove takes the entry out", async () => {
    preferences.current.keymap = { F5: { kind: "send", text: "x" } };
    preferences.current.keymapResolved = {
      F5: { chunks: ["x"], paste: null, bytes: 1, problem: null },
    };
    flushSync();

    document
      .querySelector("[data-keymap-row='F5']")!
      .querySelector<HTMLButtonElement>("button")!
      .click();
    await settle();

    const saved = shell.called("preferences_save").at(-1)!.args.preferences as {
      keymap: unknown;
    };
    expect(saved.keymap).toEqual({});
  });
});
