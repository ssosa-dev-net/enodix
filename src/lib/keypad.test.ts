import { describe, expect, it } from "vitest";
import { Terminal } from "@xterm/xterm";
import { applicationKeypadKey } from "./keypad";

const press = (code: string, key: string, mods: Partial<KeyboardEvent> = {}) =>
  applicationKeypadKey({
    code,
    key,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    ...mods,
  });

describe("applicationKeypadKey", () => {
  it("sends xterm's application keypad sequence for each keypad key", () => {
    const keys: [string, string, string][] = [
      ["Numpad0", "0", "\x1bOp"],
      ["Numpad1", "1", "\x1bOq"],
      ["Numpad2", "2", "\x1bOr"],
      ["Numpad3", "3", "\x1bOs"],
      ["Numpad4", "4", "\x1bOt"],
      ["Numpad5", "5", "\x1bOu"],
      ["Numpad6", "6", "\x1bOv"],
      ["Numpad7", "7", "\x1bOw"],
      ["Numpad8", "8", "\x1bOx"],
      ["Numpad9", "9", "\x1bOy"],
      ["NumpadMultiply", "*", "\x1bOj"],
      ["NumpadAdd", "+", "\x1bOk"],
      ["NumpadComma", ",", "\x1bOl"],
      ["NumpadSubtract", "-", "\x1bOm"],
      ["NumpadDecimal", ".", "\x1bOn"],
      ["NumpadDecimal", ",", "\x1bOn"],
      ["NumpadDivide", "/", "\x1bOo"],
      ["NumpadEqual", "=", "\x1bOX"],
      ["NumpadEnter", "Enter", "\x1bOM"],
    ];
    for (const [code, key, sends] of keys)
      expect(press(code, key), `${code} ${key}`).toBe(sends);
  });

  it("leaves the keypad's navigation keys (NumLock off) alone", () => {
    expect(press("Numpad7", "Home")).toBeNull();
    expect(press("Numpad1", "End")).toBeNull();
    expect(press("NumpadDecimal", "Delete")).toBeNull();
    expect(press("Numpad0", "Insert")).toBeNull();
  });

  it("leaves other keys and modified presses alone", () => {
    expect(press("Digit5", "5")).toBeNull();
    expect(press("KeyA", "a")).toBeNull();
    expect(press("Numpad5", "5", { ctrlKey: true })).toBeNull();
    expect(press("Numpad5", "5", { altKey: true })).toBeNull();
    expect(press("NumpadEnter", "Enter", { metaKey: true })).toBeNull();
  });
});

describe("xterm.js and the application keypad", () => {
  it("tracks the mode the device sets, which is what this is sent for", async () => {
    const terminal = new Terminal({ allowProposedApi: true });
    expect(terminal.modes.applicationKeypadMode).toBe(false);
    await new Promise<void>((resolve) => terminal.write("\x1b=", resolve));
    expect(terminal.modes.applicationKeypadMode).toBe(true);
    await new Promise<void>((resolve) => terminal.write("\x1b>", resolve));
    expect(terminal.modes.applicationKeypadMode).toBe(false);
    terminal.dispose();
  });
});
