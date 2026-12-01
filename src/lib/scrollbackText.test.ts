// The text saved from a terminal's scrollback (#105), against the real
// xterm.js buffer: what is written to the terminal comes back as the lines
// the device wrote, wrapped rows joined.

import { Terminal } from "@xterm/xterm";
import { describe, expect, test } from "vitest";
import { scrollbackText } from "./scrollbackText";

function write(terminal: Terminal, text: string) {
  return new Promise<void>((done) => terminal.write(text, done));
}

describe("scrollbackText", () => {
  test("a line wider than the terminal comes back as one line", async () => {
    const terminal = new Terminal({
      cols: 10,
      rows: 5,
      allowProposedApi: true,
    });
    await write(terminal, "0123456789abcdefghij0123\r\nshort\r\n");

    expect(scrollbackText(terminal.buffer.active)).toBe(
      "0123456789abcdefghij0123\nshort",
    );
  });

  test("a space at the end of a wrapped row is kept, the last one is not", async () => {
    const terminal = new Terminal({ cols: 5, rows: 5, allowProposedApi: true });
    await write(terminal, "ab cd efg  \r\n");

    expect(scrollbackText(terminal.buffer.active)).toBe("ab cd efg");
  });

  test("the scrollback above the screen is included, the empty end is not", async () => {
    const terminal = new Terminal({
      cols: 20,
      rows: 3,
      allowProposedApi: true,
    });
    let text = "";
    for (let line = 1; line <= 10; line += 1) text += `line ${line}\r\n`;
    await write(terminal, text);

    const saved = scrollbackText(terminal.buffer.active).split("\n");
    expect(saved[0]).toBe("line 1");
    expect(saved.at(-1)).toBe("line 10");
    expect(saved).toHaveLength(10);
  });

  test("lines the device left empty in the middle stay", async () => {
    const terminal = new Terminal({
      cols: 20,
      rows: 5,
      allowProposedApi: true,
    });
    await write(terminal, "one\r\n\r\ntwo\r\n");

    expect(scrollbackText(terminal.buffer.active)).toBe("one\n\ntwo");
  });

  test("a cleared terminal saves nothing", async () => {
    const terminal = new Terminal({
      cols: 20,
      rows: 3,
      allowProposedApi: true,
    });
    await write(terminal, "a\r\nb\r\nc\r\nd\r\ne\r\n");
    terminal.clear();
    terminal.reset();

    expect(scrollbackText(terminal.buffer.active)).toBe("");
  });
});
