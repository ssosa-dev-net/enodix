// The shells this computer can open, as every place that offers them shows
// them (the preferences, quick connect, the palette): one list, so that a
// shell of the user's own (#210) is in all of them, or in none, at once.

import { localShells, type LocalShell } from "./session";

export const shellList = $state({
  /** Null until the computer has answered. */
  shells: null as LocalShell[] | null,
});

let latest = 0;

/** Asks for the list again: when a place that shows it opens, and after a
 * change to the user's own shells. */
export async function refreshShells() {
  const mine = ++latest;
  let shells: LocalShell[];
  try {
    shells = await localShells();
  } catch {
    shells = shellList.shells ?? [];
  }
  // An answer asked for earlier may come later.
  if (mine === latest) shellList.shells = shells;
}
