import { expect, test } from "vitest";
import { visible, visibleName } from "./visible";

test("a name keeps what everyday writing needs", () => {
  for (const name of [
    "core1",
    "Z\u00fcrich",
    "\u2601\uFE0F Cloud",
    "\u{1F468}\u200D\u{1F4BB} ops",
    "\u{1F3F3}\uFE0F\u200D\u{1F308}",
    "1\uFE0F\u20E3 first",
    "\u0645\u06CC\u200C\u062E\u0648\u0627\u0647\u0645",
    "\u0DC1\u0DCA\u200D\u0DBB\u0DD3",
  ])
    expect(visibleName(name)).toBe(name);
});

test("a name shows what hides in it", () => {
  for (const name of [
    "core1\u200B",
    "core1\u200D",
    "core1\uFE0F",
    "\u200Ccore1",
    "\u2601\uFE0F\uFE0F",
    "\u2601\u200D\u200Dx",
    "a\u202Eb",
    "a\u{E0061}",
    "a\u001Bb",
  ])
    expect(visibleName(name)).toContain("\\u{");
  expect(visibleName("a\u202Eb")).toBe("a\\u{202E}b");
  // A command shows them all.
  expect(visible("\u2601\uFE0F")).toBe("\u2601\\u{FE0F}");
});
