// What a tab marks while it is not shown (#106): it printed something, or it
// rang the bell. The rule lives here, apart from the page, so that a test
// can reach it.

export type Mark = "output" | "bell";

/** What a terminal's bell does (the core's preference `bell`). */
export type BellPreference = "off" | "mark" | "sound";

export class TabMarks {
  #marks = $state<Record<number, Mark>>({});

  /** The mark of `tab`, if it has one. */
  of(tab: number): Mark | null {
    return this.#marks[tab] ?? null;
  }

  /**
   * `tab` printed something (`output`) or rang (`bell`). A tab that is
   * shown is being looked at and gets no mark; a bell counts for more than
   * output and is not taken back by output after it.
   */
  note(tab: number, kind: Mark, shown: boolean) {
    if (shown) return;
    const now = this.#marks[tab];
    if (now === "bell" || now === kind) return;
    this.#marks[tab] = kind;
  }

  /**
   * A bell, as the preference says: `off` does nothing at all, `mark` marks
   * a tab that is not shown, `sound` also plays the sound, whether the tab
   * is shown or not.
   */
  ring(
    tab: number,
    preference: BellPreference,
    shown: boolean,
    sound: () => void,
  ) {
    if (preference === "off") return;
    this.note(tab, "bell", shown);
    if (preference === "sound") sound();
  }

  /** The tabs that are shown now have been seen: their marks go. */
  seen(shown: (tab: number) => boolean) {
    for (const key of Object.keys(this.#marks)) {
      if (shown(Number(key))) delete this.#marks[Number(key)];
    }
  }

  /** The tab is gone. */
  forget(tab: number) {
    delete this.#marks[tab];
  }
}
