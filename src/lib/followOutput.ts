import type { Terminal } from "@xterm/xterm";

/**
 * Keeps a terminal that is at its newest line there when it is resized out of
 * sight (a pane being split, a tab in the background).
 *
 * xterm.js 6 measures its screen again only once it is drawn. Output that
 * comes between the resize and that moment is scrolled by the old height,
 * which leaves the terminal some lines up, as if the user had scrolled: new
 * output then stays below the edge of the pane.
 */
export function followOutput(
  terminal: Pick<
    Terminal,
    "buffer" | "onRender" | "onResize" | "scrollToBottom"
  >,
): void {
  let following = false;
  terminal.onResize(() => {
    const { viewportY, baseY } = terminal.buffer.active;
    following ||= viewportY === baseY;
  });
  terminal.onRender(() => {
    if (!following) return;
    following = false;
    const { viewportY, baseY } = terminal.buffer.active;
    if (viewportY !== baseY) terminal.scrollToBottom();
  });
}
