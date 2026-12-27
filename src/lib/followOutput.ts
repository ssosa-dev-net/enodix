import type { Terminal } from "@xterm/xterm";

/** Further than any terminal can scroll. */
const TO_THE_END = 1_000_000;

/** What xterm.js 6.0.0 keeps to itself, and has no public call for. */
type Internals = {
  _core?: {
    /** Gives the scrollbar the terminal's height as it is now. */
    _viewport?: { _sync?: () => void };
    /** Whether it takes the user to have scrolled up. */
    _bufferService?: { isUserScrolling?: boolean };
    /** Puts its hidden text field, which takes the keys, at the cursor. */
    _syncTextArea?: () => void;
  };
};

/**
 * Shows the newest line, and has xterm.js follow the output from there.
 *
 * Its scrollbar is measured first: xterm.js does that too early for a
 * terminal that got its new size before it was on screen. The scrollbar then
 * keeps the old height, in which everything fits, and nothing scrolls, not
 * even for a key. And it can still take the terminal for one that the user
 * scrolled up, even with nothing to scroll.
 */
export function showNewest(terminal: Pick<Terminal, "scrollLines">): void {
  const core = (terminal as unknown as Internals)._core;
  core?._viewport?._sync?.();
  terminal.scrollLines(TO_THE_END);
  if (core?._bufferService) core._bufferService.isUserScrolling = false;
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
 *
 * The hidden text field that takes the keys follows the cursor only when that
 * moves. After a resize it is put there too: left below the edge of a pane
 * that got smaller, it makes the browser scroll the whole terminal out of
 * place to reach it, once it has the keys.
 */
export function followOutput(
  terminal: Pick<Terminal, "buffer" | "onRender" | "onResize" | "scrollLines">,
): void {
  let resized = false;
  let following = false;
  terminal.onResize(() => {
    const { viewportY, baseY } = terminal.buffer.active;
    resized = true;
    following ||= viewportY === baseY;
  });
  terminal.onRender(() => {
    if (!resized) return;
    const follow = following;
    resized = following = false;
    // The rest of xterm.js has the new size right after this.
    queueMicrotask(() => {
      if (follow) showNewest(terminal);
      (terminal as unknown as Internals)._core?._syncTextArea?.();
    });
  });
}
