// The text of a terminal's scrollback (#105), for saving it to a file. xterm.js
// keeps what a program wrote as rows of the terminal's width; a row that
// only continues the one above it (`isWrapped`) is not a line of its own, so
// the rows are joined back into the lines the device wrote.

/** The part of xterm.js's buffer this reads (`terminal.buffer.active`). */
export interface ScrollbackBuffer {
  readonly length: number;
  getLine(row: number): ScrollbackRow | undefined;
}

export interface ScrollbackRow {
  readonly isWrapped: boolean;
  translateToString(trimRight?: boolean): string;
}

/**
 * Every line of the buffer, the scrollback and the screen, as text: wrapped
 * rows joined, trailing spaces of each line and the empty lines at the end
 * (the unused part of the screen) dropped. Lines are separated by `\n`.
 */
export function scrollbackText(buffer: ScrollbackBuffer): string {
  const lines: string[] = [];
  let current: string | null = null;
  for (let row = 0; row < buffer.length; row += 1) {
    const line = buffer.getLine(row);
    if (!line) continue;
    // The full width while the next row may continue it: a space at a
    // row's end is part of the line then.
    const continues = buffer.getLine(row + 1)?.isWrapped ?? false;
    const text = line.translateToString(!continues);
    if (line.isWrapped && current !== null) {
      current += text;
    } else {
      if (current !== null) lines.push(current);
      current = text;
    }
  }
  if (current !== null) lines.push(current);
  while (lines.length > 0 && lines[lines.length - 1].trim() === "") {
    lines.pop();
  }
  return lines.map((line) => line.trimEnd()).join("\n");
}
