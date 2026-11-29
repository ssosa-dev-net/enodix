// Finds the terminal's bell in the raw output of a session (#106): a BEL
// byte that is not the end of an operating system command (a window title
// is set with `ESC ] 0 ; title BEL`). It reads the bytes before xterm.js
// does, because a tab that is not shown holds its output aside and xterm.js
// rings only when it parses it, which is when the tab is shown and there is
// nothing left to mark.

type State =
  "ground" | "escape" | "osc" | "oscEscape" | "string" | "stringEscape";

export class BellScanner {
  #state: State = "ground";

  /** Whether `bytes` hold a bell, going on from where the last call ended. */
  feed(bytes: Uint8Array): boolean {
    let rang = false;
    for (const byte of bytes) {
      switch (this.#state) {
        case "ground":
          if (byte === 0x07) rang = true;
          else if (byte === 0x1b) this.#state = "escape";
          break;
        case "escape":
          if (byte === 0x5d) this.#state = "osc";
          // DCS, SOS, PM and APC strings end at ST only.
          else if ([0x50, 0x58, 0x5e, 0x5f].includes(byte))
            this.#state = "string";
          else if (byte === 0x1b) this.#state = "escape";
          else this.#state = "ground";
          break;
        case "osc":
          if (byte === 0x07) this.#state = "ground";
          else if (byte === 0x1b) this.#state = "oscEscape";
          break;
        case "oscEscape":
          this.#state = byte === 0x5c ? "ground" : "osc";
          break;
        case "string":
          if (byte === 0x1b) this.#state = "stringEscape";
          break;
        case "stringEscape":
          this.#state = byte === 0x5c ? "ground" : "string";
          break;
      }
    }
    return rang;
  }
}
