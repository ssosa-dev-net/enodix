// A long paste's question keeps what made it ask in view (#255): the
// control characters named with their lines, the guarded commands, and
// the line count, above the text, which is the part that scrolls.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import PasteConfirm from "./PasteConfirm.svelte";
import { controlLinesOf, type GuardedLine } from "./paste";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function longText(lines: number): string {
  return Array.from(
    { length: lines },
    (_, index) => `line ${index + 1}\n`,
  ).join("");
}

function show(props: Record<string, unknown>): HTMLElement {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(PasteConfirm, {
    target,
    props: {
      text: longText(500),
      lineCount: 500,
      target: "r1",
      environment: null,
      lineDelayMs: 0,
      onsend: () => {},
      oncancel: () => {},
      ...props,
    },
  });
  flushSync();
  return target.querySelector("[data-paste-confirm]") as HTMLElement;
}

/** Whether `a` comes before `b` in the card. */
function before(a: Element, b: Element): boolean {
  return !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
}

test("a long paste names the lines with control characters above its text", () => {
  const card = show({
    controls: true,
    controlLines: [
      { number: 3, characters: ["U+202E"] },
      { number: 480, characters: ["^[ (U+001B)", "^H (U+0008)"] },
      { number: 490, characters: ["^M (U+000D)"] },
      { number: 495, characters: ["U+200B"] },
      { number: 499, characters: ["^G (U+0007)"] },
    ],
    controlLineCount: 7,
  });
  const controls = card.querySelector("[data-paste-controls]")!;
  expect(controls.getAttribute("data-paste-controls")).toBe("7");
  const named = [...card.querySelectorAll("[data-paste-control-line]")].map(
    (line) => line.textContent?.trim(),
  );
  // The first three, then how many more: the card stays short.
  expect(named).toEqual([
    "Line 3: U+202E",
    "Line 480: ^[ (U+001B), ^H (U+0008)",
    "Line 490: ^M (U+000D)",
  ]);
  expect(
    card.querySelector("[data-paste-control-more]")?.textContent?.trim(),
  ).toBe("and 4 more lines");
  // The line count and the characters come before the text, which is
  // the one part that scrolls; the buttons after it.
  const text = card.querySelector("[data-paste-text]")!;
  expect(card.querySelector("[data-paste-lines]")?.textContent).toBe(
    "500 lines",
  );
  expect(before(controls, text)).toBe(true);
  expect(before(text, card.querySelector("[data-paste=send]")!)).toBe(true);
});

test("a paste with no control characters names none", () => {
  const card = show({});
  expect(card.querySelector("[data-paste-controls]")).toBeNull();
  expect(card.querySelector("[data-paste-control-line]")).toBeNull();
});

test("a few lines are all named, with no count of more", () => {
  const card = show({
    controls: true,
    controlLines: [{ number: 1, characters: ["^[ (U+001B)"] }],
    controlLineCount: 1,
  });
  expect(card.querySelectorAll("[data-paste-control-line]")).toHaveLength(1);
  expect(card.querySelector("[data-paste-control-more]")).toBeNull();
});

test("the guarded commands are named above their list, which may scroll", () => {
  const guarded: GuardedLine[] = Array.from({ length: 12 }, (_, index) => ({
    number: 400 + index,
    line: index % 2 ? "reload" : "erase flash:",
    command: index % 2 ? "rel[oad]" : "era[se] fla[sh:]",
    source: "everywhere",
    sessions: [],
  }));
  const card = show({ guarded });
  const heading = card.querySelector("[data-guarded-commands]")!;
  expect(heading.getAttribute("data-guarded-commands")).toBe(
    "era[se] fla[sh:], rel[oad]",
  );
  expect(heading.textContent).toContain("These 12 lines run");
  expect(before(heading, card.querySelector("[data-paste-text]")!)).toBe(true);
  // Enter by reflex cancels.
  expect(document.activeElement?.getAttribute("data-paste")).toBe("cancel");
});

test("a paste to several sessions names each line once with every character", () => {
  expect(
    controlLinesOf([
      {
        controlLines: [{ number: 2, characters: ["^[ (U+001B)"] }],
        controlLineCount: 1,
      },
      {
        controlLines: [
          { number: 1, characters: ["U+202E"] },
          { number: 2, characters: ["^[ (U+001B)", "^H (U+0008)"] },
        ],
        controlLineCount: 2,
      },
      {},
    ]),
  ).toEqual({
    controlLines: [
      { number: 1, characters: ["U+202E"] },
      { number: 2, characters: ["^[ (U+001B)", "^H (U+0008)"] },
    ],
    controlLineCount: 2,
  });
});
