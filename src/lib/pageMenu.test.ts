import { afterEach, expect, test } from "vitest";
import { noPageMenu } from "./pageMenu";

noPageMenu();

afterEach(() => {
  document.getSelection()?.removeAllRanges();
  document.body.replaceChildren();
});

/** Whether a right-click on `selector` would show the engine's menu. */
function shown(selector: string, x = 0): boolean {
  const event = new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
    clientX: x,
  });
  document.querySelector(selector)!.dispatchEvent(event);
  return !event.defaultPrevented;
}

test("a right-click beside text shows no menu of the engine's, which can reload the window", () => {
  document.body.innerHTML = "<main><p>router1</p><button>Open</button></main>";
  expect(shown("main")).toBe(false);
  expect(shown("p")).toBe(false);
  expect(shown("button")).toBe(false);
});

test("a field keeps the engine's menu, for Cut, Copy and Paste", () => {
  document.body.innerHTML =
    "<input><textarea></textarea><div contenteditable><b>x</b></div>";
  expect(shown("input")).toBe(true);
  expect(shown("textarea")).toBe(true);
  expect(shown("b")).toBe(true);
});

test("a terminal keeps it: xterm.js puts its field under the pointer", () => {
  document.body.innerHTML = "<div class=xterm><canvas></canvas></div>";
  expect(shown("canvas")).toBe(true);
});

test.each([
  "<input type=checkbox>",
  "<input type=color>",
  "<input disabled>",
  "<input readonly>",
  "<fieldset disabled><input></fieldset>",
])("%s is no field to type in: its menu would be the page's", (field) => {
  document.body.innerHTML = field;
  expect(shown("input")).toBe(false);
});

test("nor is a disabled text area", () => {
  document.body.innerHTML = "<textarea disabled></textarea>";
  expect(shown("textarea")).toBe(false);
});

test("selected text keeps the engine's menu, for Copy, and only on it", () => {
  // jsdom lays nothing out: the selection is said to be 100 pixels wide.
  Range.prototype.getClientRects = () =>
    [new DOMRect(0, 0, 100, 20)] as unknown as DOMRectList;
  document.body.innerHTML = "<p>router1</p>";
  expect(shown("p", 50)).toBe(false);
  document.getSelection()!.selectAllChildren(document.querySelector("p")!);
  expect(shown("p", 50)).toBe(true);
  expect(shown("p", 150)).toBe(false);
});
