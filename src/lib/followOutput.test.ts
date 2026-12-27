import { describe, expect, it } from "vitest";
import { followOutput } from "./followOutput";

/** A terminal's scroll position, and its two events to fire by hand. */
function screen(viewportY: number, baseY: number) {
  const at = { viewportY, baseY };
  let resized = () => {};
  let rendered = () => {};
  const off = { dispose: () => {} };
  followOutput({
    buffer: { active: at },
    onResize: (listener: () => void) => ((resized = listener), off),
    onRender: (listener: () => void) => ((rendered = listener), off),
    scrollToBottom: () => (at.viewportY = at.baseY),
  } as unknown as Parameters<typeof followOutput>[0]);
  return { at, resize: () => resized(), render: () => rendered() };
}

describe("a terminal resized out of sight", () => {
  it("is at its newest line again once it is drawn", () => {
    const { at, resize, render } = screen(39, 39);
    resize();
    // Output, scrolled by the height from before.
    at.baseY = 53;
    resize();
    render();
    expect(at.viewportY).toBe(53);
  });

  it("stays where the user scrolled to", () => {
    const { at, resize, render } = screen(10, 39);
    resize();
    render();
    expect(at.viewportY).toBe(10);

    // Scrolled up later, with no resize: drawing it moves nothing.
    at.viewportY = 39;
    resize();
    render();
    at.viewportY = 20;
    render();
    expect(at.viewportY).toBe(20);
  });
});
