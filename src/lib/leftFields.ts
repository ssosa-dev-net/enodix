// Fields of the details that are saved as they are left (#650). Closing the
// main window leaves the one being typed in first, so its save may still run,
// or fail, or find that the file changed on disk meanwhile (#596).

import { onDestroy } from "svelte";
import { editsEnded } from "./inventory.svelte";

/** A folder's description in the details, which shows both versions if it
 * changed on disk, for the user to choose. */
interface Description {
  /** The folder, as a question names it, while what is typed for it is not
   * saved; else null. */
  unsaved: () => string | null;
  /** Ends with the saves of it begun so far. */
  saved: () => Promise<unknown>;
}

const open = new Set<Description>();

/** Lists the description of this component. Call during component setup. */
export function listDescription(description: Description) {
  open.add(description);
  onDestroy(() => open.delete(description));
}

/** How long a save may take before the window goes on without it. */
const PATIENCE_MS = 2000;

/** Resolves once the fields left so far are saved, or not (`failedEdits`,
 * `unsavedDescriptions`), or take too long. */
export async function leftFieldsSaved(): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([
    Promise.allSettled([editsEnded(), ...[...open].map((one) => one.saved())]),
    new Promise((done) => (timer = setTimeout(done, PATIENCE_MS))),
  ]);
  clearTimeout(timer);
}

/** The folders whose description, as typed, is not saved. */
export function unsavedDescriptions(): string[] {
  return [...open].flatMap((one) => one.unsaved() ?? []);
}
