import { expect, test } from "vitest";
import { wheelSideways } from "./sideways";

function wheel(room: number, by: WheelEventInit) {
  const bar = document.createElement("div");
  Object.defineProperty(bar, "scrollWidth", { value: 400 });
  Object.defineProperty(bar, "clientWidth", { value: room });
  bar.addEventListener("wheel", wheelSideways);
  const event = new WheelEvent("wheel", { cancelable: true, ...by });
  bar.dispatchEvent(event);
  return [bar.scrollLeft, event.defaultPrevented];
}

test("the wheel moves a row that does not fit, and only that", () => {
  expect(wheel(300, { deltaY: 40 })).toEqual([40, true]);
  expect(wheel(300, { deltaX: 25, deltaY: 40 })).toEqual([25, true]);
  expect(wheel(300, {})).toEqual([0, false]);
  expect(wheel(400, { deltaY: 40 })).toEqual([0, false]);
});
