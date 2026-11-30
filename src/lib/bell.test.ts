// The bell found in raw output (#106).

import { describe, expect, test } from "vitest";
import { BellScanner } from "./bell";

const BEL = "\x07";
const ESC = "\x1b";
/** The string terminator: ESC and a backslash. */
const ST = `${ESC}\\`;

const bytes = (text: string) => new TextEncoder().encode(text);
const rings = (...chunks: string[]) => {
  const scanner = new BellScanner();
  return chunks.map((chunk) => scanner.feed(bytes(chunk)));
};

describe("the bell", () => {
  test("a BEL in text rings", () => {
    expect(rings(`ding${BEL}\r\n`)).toEqual([true]);
    expect(rings("plain output\r\n")).toEqual([false]);
  });

  test("the BEL that ends a window title is not a bell", () => {
    expect(rings(`${ESC}]0;router-1${BEL}prompt# `)).toEqual([false]);
    expect(rings(`${ESC}]2;a title${ST}prompt# `)).toEqual([false]);
  });

  test("a bell after a title still rings", () => {
    expect(rings(`${ESC}]0;router-1${BEL}${BEL}`)).toEqual([true]);
    expect(rings(`${ESC}]2;a title${ST}${BEL}`)).toEqual([true]);
  });

  test("a sequence cut between reads is followed across them", () => {
    expect(rings(`${ESC}]0;rou`, "ter-1", `${BEL}done`)).toEqual([
      false,
      false,
      false,
    ]);
    expect(rings(ESC, `]0;t${BEL}`, BEL)).toEqual([false, false, true]);
    expect(rings(`${ESC}]0;t${ESC}`, `\\${BEL}`)).toEqual([false, true]);
  });

  test("a BEL inside a device control string is not a bell", () => {
    expect(rings(`${ESC}P1$r${BEL}${ST}`)).toEqual([false]);
    expect(rings(`${ESC}P1$r${BEL}${ST}${BEL}`)).toEqual([true]);
  });

  test("an escape that starts nothing does not swallow the next bytes", () => {
    expect(rings(`${ESC}[31mred${BEL}`)).toEqual([true]);
    expect(rings(`${ESC}${ESC}]0;x${BEL}${BEL}`)).toEqual([true]);
  });

  test("CAN and SUB abort a string, so the next bell rings", () => {
    expect(rings(`${ESC}]0;title\x18${BEL}`)).toEqual([true]);
    expect(rings(`${ESC}]0;title\x1a${BEL}`)).toEqual([true]);
    expect(rings(`${ESC}P1$r\x18${BEL}`)).toEqual([true]);
  });

  test("a chunk with no escape is searched whole, and leaves the state alone", () => {
    const scanner = new BellScanner();
    expect(scanner.feed(bytes("no escape here\r\n"))).toBe(false);
    expect(scanner.feed(bytes(`ding${BEL}`))).toBe(true);
    // Inside a title, the fast path must not be taken.
    expect(scanner.feed(bytes(`${ESC}]0;t`))).toBe(false);
    expect(scanner.feed(bytes(`still a title${BEL}`))).toBe(false);
    expect(scanner.feed(bytes(`${BEL}`))).toBe(true);
  });
});
