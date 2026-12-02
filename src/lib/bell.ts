// Finds the terminal's bell in the raw output of a session (#106): a BEL
// byte that is not the end of an operating system command (a window title
// is set with `ESC ] 0 ; title BEL`). It reads the bytes as they arrive,
// whether the tab is shown or not; it was written when a tab not shown held
// its output aside, so that xterm.js rang only once the tab was shown (a
// hidden terminal has parsed its output since #102).

type State =
  "ground" | "escape" | "osc" | "oscEscape" | "string" | "stringEscape";

export class BellScanner {
  #state: State = "ground";

  /** Whether `bytes` hold a bell, going on from where the last call ended. */
  feed(bytes: Uint8Array): boolean {
    // Most output holds no escape at all: then it is a search for one byte.
    if (this.#state === "ground" && !bytes.includes(0x1b)) {
      return bytes.includes(0x07);
    }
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
          // BEL and ST end the string; CAN and SUB abort it, as in xterm.
          if (byte === 0x07 || byte === 0x18 || byte === 0x1a)
            this.#state = "ground";
          else if (byte === 0x1b) this.#state = "oscEscape";
          break;
        case "oscEscape":
          this.#state = byte === 0x5c ? "ground" : "osc";
          break;
        case "string":
          if (byte === 0x18 || byte === 0x1a) this.#state = "ground";
          else if (byte === 0x1b) this.#state = "stringEscape";
          break;
        case "stringEscape":
          this.#state = byte === 0x5c ? "ground" : "string";
          break;
      }
    }
    return rang;
  }
}
