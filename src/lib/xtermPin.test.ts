// The app reads private fields of xterm.js (`terminalInput.ts`: its
// `onUserInput` hook, which tells typed keys from the terminal's replies;
// `handover.ts`: the mouse report encoding and the hidden cursor). They can
// change in any release, so xterm.js and its addons are pinned to the exact
// version that was tried, and these tests fail when the installed one does
// not have what the app reads (#112): without the hook typed keys would
// count as replies and no longer stop a snippet's steps.

import { Terminal } from "@xterm/xterm";
import { describe, expect, test } from "vitest";
import pinned from "../../package.json";
import { unserializedModes } from "./handover";
import { terminalInput } from "./terminalInput";

/** The package.json of each installed xterm package. */
const installed = import.meta.glob<{ version: string }>(
  "/node_modules/@xterm/*/package.json",
  { eager: true, import: "default" },
);
const versionOf = (name: string) =>
  installed[`/node_modules/${name}/package.json`]?.version;

const XTERM = [
  "@xterm/xterm",
  "@xterm/addon-fit",
  "@xterm/addon-search",
  "@xterm/addon-serialize",
  "@xterm/addon-webgl",
];

describe("xterm.js is pinned", () => {
  const dependencies = pinned.dependencies as Record<string, string>;

  for (const name of XTERM) {
    test(`${name} is an exact version, and the installed one`, () => {
      // Not `^6.0.0` or `~6.0.0`: an upgrade is a deliberate change.
      expect(dependencies[name]).toMatch(/^\d+\.\d+\.\d+$/);
      expect(versionOf(name)).toBe(dependencies[name]);
    });
  }
});

describe("the xterm.js internals the app reads are there", () => {
  test("the user input hook that tells typed keys from replies", () => {
    const terminal = new Terminal();
    terminal.open(document.body.appendChild(document.createElement("div")));
    // `terminalInput` throws when the hook is gone: loudly, not by
    // counting every typed key as a reply.
    expect(() => terminalInput(terminal, () => {})).not.toThrow();
    terminal.dispose();
  });

  test("terminalInput refuses a terminal without the hook", () => {
    const stub = { _core: {}, onData: () => ({}), onBinary: () => ({}) };
    expect(() => terminalInput(stub as unknown as Terminal, () => {})).toThrow(
      /internals changed/,
    );
  });

  test("the mouse report encoding and the hidden cursor", () => {
    const terminal = new Terminal();
    terminal.open(document.body.appendChild(document.createElement("div")));
    const core = (
      terminal as unknown as {
        _core: {
          coreMouseService: { activeEncoding: string };
          coreService: { isCursorHidden: boolean };
        };
      }
    )._core;
    expect(typeof core.coreMouseService.activeEncoding).toBe("string");
    expect(typeof core.coreService.isCursorHidden).toBe("boolean");
    // And they are what `unserializedModes` reports for them.
    terminal.write("\x1b[?1006h\x1b[?25l");
    return new Promise<void>((resolve) =>
      terminal.write("", () => {
        expect(unserializedModes(terminal)).toBe("\x1b[?1006h\x1b[?25l");
        terminal.dispose();
        resolve();
      }),
    );
  });
});
