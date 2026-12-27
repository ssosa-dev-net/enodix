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
    scrollLines: (lines: number) => {
      const line = Math.min(at.viewportY + lines, at.baseY);
      at.viewportY = Math.max(line, 0);
    },
  } as unknown as Parameters<typeof followOutput>[0]);
  return {
    at,
    resize: () => resized(),
    render: async () => {
      rendered();
      await Promise.resolve();
    },
  };
}

describe("a terminal whose size changes", () => {
  it("is at its newest line again once it is drawn", async () => {
    const { at, resize, render } = screen(39, 39);
    resize();
    // Output, scrolled by the height from before.
    at.baseY = 53;
    resize();
    await render();
    expect(at.viewportY).toBe(53);
  });

  it("stays where the user scrolled to", async () => {
    const { at, resize, render } = screen(10, 39);
    resize();
    await render();
    expect(at.viewportY).toBe(10);

    // Scrolled up later, with no resize: drawing it moves nothing.
    at.viewportY = 39;
    resize();
    await render();
    at.viewportY = 20;
    await render();
    expect(at.viewportY).toBe(20);
  });
});
