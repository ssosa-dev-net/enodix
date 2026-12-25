// The preview of an import is read again when a profile is named, and a
// second name can be changed while it is still being read.

/** Reads again and again until nothing was changed while it read. */
export function readAgain(read: () => Promise<void>) {
  let changed = false;
  return {
    /** Something was changed while a read runs: one more is needed. */
    changed() {
      changed = true;
    },
    /** Fails as the last read does. */
    async run() {
      do {
        changed = false;
        try {
          await read();
        } catch (reason) {
          if (!changed) throw reason;
        }
      } while (changed);
    },
  };
}
