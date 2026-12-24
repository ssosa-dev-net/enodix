// A form open on an entry of a workspace-wide file (a snippet, a platform,
// a highlight rule) while that entry changes on disk (#521). With nothing
// edited the form follows the file; with edits it keeps them and shows both
// versions, for the user to choose (ChangedOnDisk.svelte). The core refuses a
// save over another version than the form was shown, and says which it is.

import { untrack } from "svelte";
import { inventory } from "./inventory.svelte";
import { ChangedOnDisk } from "./workspace";

interface Form<T extends { name: string }> {
  /** The entry as the form was last shown it, which it saves over;
   * null: there is none (no form, or one for a new entry). */
  shown: () => T | null;
  /** The entry called `name` (see `sameName`) as the workspace lists it
   * now; null: it lists none. */
  listed: (name: string) => T | null;
  /** The entry as the form would save it; null: no form is open. */
  mine: () => T | null;
  /** Whether the user changed anything in the form. */
  edited: () => boolean;
  saving: () => boolean;
  /** Fills the form with `now`, dropping what is in it; null: closes it. */
  take: (now: T | null) => void;
  /** Keeps what is in the form, to be saved over `now` (null: as new). */
  keep: (now: T | null) => void;
}

/** Whether both name the same entry, as the core tells: ignoring blanks
 * around them, case and Unicode form. */
export function sameName(a: string, b: string): boolean {
  const plain = (name: string) => name.trim().normalize("NFC").toLowerCase();
  return plain(a) === plain(b);
}

/** Whether both say the same, whatever the order of their keys; a value left
 * out is null. */
function same(a: unknown, b: unknown): boolean {
  const text = (value: unknown) =>
    JSON.stringify(value, (_, part: unknown) =>
      part !== null && typeof part === "object" && !Array.isArray(part)
        ? Object.fromEntries(
            Object.entries(part)
              .filter(([, held]) => held !== null)
              .sort(([one], [other]) => (one < other ? -1 : 1)),
          )
        : part,
    );
  return text(a) === text(b);
}

/** Follows the entry a form is open on. Call during component setup. */
export function followOnDisk<T extends { name: string }>(form: Form<T>) {
  /** What the file holds, as last heard, from a reload or a refused save. */
  let heard = $state.raw<{ now: T | null } | null>(null);
  /** The entry whose edits the user kept, to be saved as a new one, after it
   * went from the disk: it may come back (a branch switched twice). */
  let gone = $state.raw<T | null>(null);
  let workspace = inventory.workspace;

  // Only a reload is news: what a refused save said is newer than the list
  // shown before it.
  $effect(() => {
    const latest = inventory.workspace;
    if (form.saving() || latest === workspace) return;
    workspace = latest;
    untrack(() => {
      const about = form.shown() ?? gone;
      if (latest === null || about === null) return;
      heard = { now: $state.snapshot(form.listed(about.name)) as T | null };
    });
  });

  /** The other version, if the file holds one. */
  const other = $derived.by(() => {
    const shown = form.shown();
    if (heard === null || form.saving()) return null;
    if (shown !== null) return same(heard.now, shown) ? null : heard;
    // Back on disk, and in the way of the new one unless that has another
    // name by now.
    const mine = form.mine();
    if (gone === null || heard.now === null || mine === null) return null;
    return sameName(mine.name, heard.now.name) ? heard : null;
  });

  // Nothing to choose between: the form follows.
  $effect(() => {
    if (other === null || other.now === null) return;
    const { now } = other;
    // Back as the user knew it when they kept theirs: they chose already.
    const known = form.shown() === null && same(now, gone);
    if (known || same(form.mine(), now)) untrack(() => form.keep(now));
    else if (form.shown() !== null && !form.edited())
      untrack(() => form.take(now));
  });

  return {
    /** The version on disk to choose or not; `now` null: it is gone. */
    get other() {
      return other;
    },
    /** `failure`, why a save failed, in words; null if the file holds
     * another version, which is shown for the user to choose. */
    refused(failure: unknown): string | null {
      if (!(failure instanceof ChangedOnDisk)) return String(failure);
      heard = { now: failure.now as T | null };
      return null;
    },
    choose(keep: "mine" | "theirs") {
      if (other === null) return;
      const { now } = other;
      if (keep === "theirs") return form.take(now);
      gone = now === null ? form.shown() : null;
      form.keep(now);
    },
    /** Forgets what was heard: another form opens. */
    forget() {
      heard = null;
      gone = null;
    },
  };
}
