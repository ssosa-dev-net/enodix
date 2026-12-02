// The command window's state (#119): a line, or several, written and
// corrected before it is sent, where it goes, and what was sent before.
// One per window (each window is a JavaScript context of its own), kept in
// memory: closing the bar keeps the text and the history, closing the
// window forgets them. The bar only holds this; sending goes through the
// window's paste path (`pasteText`, the group paste plan, the sessions'
// own plan), never from here.

/** Where a line goes: the active session alone, the multi-send group, or
 * the sessions this window shows. */
export type CommandTarget = "session" | "group" | "shown";

export const COMMAND_TARGETS: { target: CommandTarget; name: string }[] = [
  { target: "session", name: "This session" },
  { target: "group", name: "Multi-send group" },
  { target: "shown", name: "Shown here" },
];

/** How many sent texts are kept. */
export const HISTORY_LIMIT = 100;

export class CommandWindow {
  /** The bar is on screen. */
  open = $state(false);
  /** What is written in the field. */
  text = $state("");
  target = $state<CommandTarget>("session");
  /** Raised to take the keys into the field (a key pressed while the bar
   * is open but the keys are elsewhere). */
  focusRequest = $state(0);
  /** What was sent, oldest first. */
  history = $state<string[]>([]);
  /** Where Up and Down stand in `history`; null: not browsing it. */
  #at: number | null = null;
  /** What was written before browsing began. */
  #draft = "";

  /** Remembers `text` as sent (not an empty one, nor the same as the one
   * before) and leaves the field empty. */
  sent(text: string) {
    if (text.trim() !== "" && this.history.at(-1) !== text) {
      this.history = [...this.history, text].slice(-HISTORY_LIMIT);
    }
    this.text = "";
    this.#at = null;
    this.#draft = "";
  }

  /** Up: the text sent before the one shown. Whether there was one. */
  older(): boolean {
    if (this.history.length === 0) return false;
    if (this.#at === null) {
      this.#draft = this.text;
      this.#at = this.history.length;
    }
    if (this.#at === 0) return true;
    this.#at -= 1;
    this.text = this.history[this.#at];
    return true;
  }

  /** Down: the text sent after the one shown, and past the newest, what
   * was being written. Whether it was browsing. */
  newer(): boolean {
    if (this.#at === null) return false;
    this.#at += 1;
    if (this.#at >= this.history.length) {
      this.#at = null;
      this.text = this.#draft;
    } else {
      this.text = this.history[this.#at];
    }
    return true;
  }

  /** Typing in the field ends browsing: what is there is a draft now. */
  edited() {
    this.#at = null;
  }

  /** Forgets everything (for tests). */
  reset() {
    this.open = false;
    this.text = "";
    this.target = "session";
    this.history = [];
    this.#at = null;
    this.#draft = "";
  }
}

/** This window's command window. */
export const commandWindow = new CommandWindow();

/**
 * The text to send for what is in the field: its line breaks as `\n`, and
 * a last one, so that Enter in the field is Enter on the device (an empty
 * field sends a bare Enter).
 */
export function commandText(written: string): string {
  const text = written.replace(/\r\n?/g, "\n");
  return text.endsWith("\n") ? text : `${text}\n`;
}
