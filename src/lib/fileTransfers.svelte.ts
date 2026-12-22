// How many transfers each host's Files tab has running or waiting (#106),
// so that closing the tab, switching workspace or closing the app asks
// first. Each FilesTab keeps its own under a `key` of its own, so that a tab
// closing takes nothing from another whose host was given its id (#463).

let tabs = 0;

/** The key a new Files tab counts under. */
export const filesTabKey = () => `files-${++tabs}`;

const active = $state<Record<string, { host: string; count: number }>>({});

/** Sets the count of `host`'s tab `key` (0 forgets it). */
export function setActiveTransfers(host: string, count: number, key = host) {
  if (count > 0) active[key] = { host, count };
  else delete active[key];
}

/** `host`'s running and waiting transfers, or every host's. */
export function activeTransfers(host?: string): number {
  return Object.values(active)
    .filter((tab) => host === undefined || tab.host === host)
    .reduce((sum, tab) => sum + tab.count, 0);
}

/** "1 transfer", "3 transfers". */
export function transfersText(count: number): string {
  return count === 1 ? "1 transfer" : `${count} transfers`;
}

// Hosts whose Files tab holds text edited and not saved (#167), so that
// closing the tab asks first.
const unsaved = $state<Record<string, string>>({});

/** Sets whether `host`'s Files tab `key` has unsaved edits. */
export function setUnsavedEdit(host: string, dirty: boolean, key = host) {
  if (dirty) unsaved[key] = host;
  else delete unsaved[key];
}

/** How many hosts' Files tabs have unsaved edits. */
export function unsavedEdits(): number {
  return Object.keys(unsaved).length;
}

/** "1 file open in an editor has unsaved changes", "2 files ... have". */
export function unsavedEditsText(count: number): string {
  return count === 1
    ? "1 file open in an editor has unsaved changes"
    : `${count} files open in editors have unsaved changes`;
}

/** Whether `host`'s Files tab has unsaved edits. */
export function unsavedEdit(host: string): boolean {
  return Object.values(unsaved).includes(host);
}
