import type { Terminal } from "@xterm/xterm";

/** Further than any terminal can scroll. */
const TO_THE_END = 1_000_000;

/**
 * Puts a terminal that shows its newest line there for xterm.js as well,
 * which can still take it for one that the user scrolled up: up a line and
 * down again, before anything is drawn.
 */
function settle(terminal: Pick<Terminal, "scrollLines">) {
  terminal.scrollLines(TO_THE_END);
  terminal.scrollLines(-1);
  terminal.scrollLines(TO_THE_END);
}

/**
 * Keeps a terminal that is at its newest line there when its size changes
 * (a pane being split, a tab in the background).
 *
 * xterm.js 6 keeps the place of its scrollbar apart from the line shown, and
 * takes the terminal's new height for it only once it is drawn. Until then,
 * and after the scrollback was cleared, the two can differ: the next output
 * or key then leaves the terminal some lines up, as if the user had scrolled,
 * and new output stays below the edge of the pane.
 */
export function followOutput(
  terminal: Pick<Terminal, "buffer" | "onRender" | "onResize" | "scrollLines">,
): void {
  let following = false;
  terminal.onResize(() => {
    const { viewportY, baseY } = terminal.buffer.active;
    following ||= viewportY === baseY;
  });
  terminal.onRender(() => {
    if (!following) return;
    following = false;
    // The scrollbar gets the new height right after this.
    queueMicrotask(() => settle(terminal));
  });
}
