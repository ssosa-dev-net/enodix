import { Terminal } from "@xterm/xterm";
import shipped from "@xterm/xterm/lib/xterm.mjs?raw";
import { describe, expect, it } from "vitest";
import { followOutput } from "./followOutput";

/**
 * A terminal's scroll position, and its two events to fire by hand. Its
 * scrollbar moves nothing until it was measured, as that of xterm.js after a
 * resize out of sight. (What xterm.js itself does needs a browser: the smoke
 * test's area `highlighting`.)
 */
function screen(viewportY: number, baseY: number) {
  const at = { viewportY, baseY };
  const follows = { isUserScrolling: true };
  let measured = false;
  let fieldAt = "before";
  let resized = () => {};
  let rendered = () => {};
  const off = { dispose: () => {} };
  followOutput({
    buffer: { active: at },
    onResize: (listener: () => void) => ((resized = listener), off),
    onRender: (listener: () => void) => ((rendered = listener), off),
    _core: {
      _viewport: { _sync: () => (measured = true) },
      _bufferService: follows,
      _syncTextArea: () => (fieldAt = "the cursor"),
    },
    scrollLines: (lines: number) => {
      if (!measured) return;
      const line = Math.min(at.viewportY + lines, at.baseY);
      at.viewportY = Math.max(line, 0);
    },
  } as unknown as Parameters<typeof followOutput>[0]);
  return {
    at,
    follows,
    field: () => fieldAt,
    resize: () => resized(),
    render: async () => {
      rendered();
      await Promise.resolve();
    },
  };
}

describe("a terminal whose size changes", () => {
  it("is at its newest line again once it is drawn", async () => {
    const { at, follows, field, resize, render } = screen(39, 39);
    resize();
    // Output, scrolled by the height from before.
    at.baseY = 53;
    resize();
    await render();
    expect(at.viewportY).toBe(53);
    // And it goes on following, with its text field at the cursor.
    expect(follows.isUserScrolling).toBe(false);
    expect(field()).toBe("the cursor");
  });

  it("stays where the user scrolled to", async () => {
    const { at, follows, field, resize, render } = screen(10, 39);
    resize();
    await render();
    expect(at.viewportY).toBe(10);
    expect(follows.isUserScrolling).toBe(true);
    expect(field()).toBe("the cursor");

    // Scrolled up later, with no resize: drawing it moves nothing.
    at.viewportY = 39;
    resize();
    await render();
    at.viewportY = 20;
    await render();
    expect(at.viewportY).toBe(20);
  });
});

// The names are not xterm.js's public API, and `followOutput` skips one that
// is missing: without this, an update could bring the fault back in silence.
describe("the parts of xterm.js that it keeps to itself", () => {
  it("still have the names used here", () => {
    const terminal = new Terminal();
    const { _core: core } = terminal as unknown as {
      _core: {
        _bufferService: { isUserScrolling: unknown };
        _syncTextArea: unknown;
      };
    };
    expect(core._bufferService.isUserScrolling).toBe(false);
    expect(core._syncTextArea).toBeTypeOf("function");
    terminal.dispose();
    // Made only for a terminal on a page, which needs a browser.
    expect(shipped).toMatch(/this\._viewport=/);
    expect(shipped).toMatch(/\}_sync\(/);
  });
});
