// Unsaved edits to hosts in the host editor tab (#10). A host's files go
// into git, so the editor collects edits into a draft and writes them on
// Save, rather than writing the file on every change; Revert drops them.
//
// A draft keeps the host as it was when editing began (`base`) beside the
// edited copy. What is shown and saved is what differs between the two put
// on top of the host as it is saved by now (`rebase`), so a change that
// arrived meanwhile from outside the app (a git pull) shows at once and is
// kept, entry by entry in the lists (#521). Where both changed the same, the
// editor shows both, and Save waits for the user's choice (`clashes`). The
// name is not a field of the file but its file name, so it is renamed after
// the rest is saved.

import {
  inventory,
  onHostsDeleted,
  onHostsMoved,
  renameHostOrSay,
  saveHostOrSay,
  workspaceHere,
} from "./inventory.svelte";
import {
  rebase,
  same,
  settleClash,
  type HostClash,
  type Rebased,
} from "./hostMerge";
import { findHost, type Host, type Settings } from "./workspace";
import type { WorkspaceRoot } from "./madeFor";

interface Draft {
  /** The workspace the host is in: the one shown at the first edit. */
  workspace: WorkspaceRoot;
  /** The host as saved when the first edit was made. */
  base: Host;
  /** The host with the edits. */
  edited: Host;
  /** Why the last Save failed, if it did. */
  error: string | null;
  /** Whether the last Save waits for the user's choice between clashes. */
  waits: boolean;
}

/** The drafts by host id. Only the host editor makes them. */
const drafts = $state<Record<string, Draft>>({});

/** The host the editor tab that follows the selection shows, so that the
 * window can ask about its edits when that tab closes. */
export const following = $state<{ host: string | null }>({ host: null });

type HostField = Exclude<keyof Host, "id" | "settings">;
const HOST_FIELDS = (h: Host) =>
  (Object.keys(h) as (keyof Host)[]).filter(
    (key): key is HostField => key !== "id" && key !== "settings",
  );

/** The fields that differ between two versions of a host: host fields by
 * name, settings as `settings.<key>`. */
function differing(a: Host, b: Host): string[] {
  const fields: string[] = HOST_FIELDS(b).filter(
    (key) => !same(a[key], b[key]),
  );
  const keys = new Set([
    ...Object.keys(a.settings),
    ...Object.keys(b.settings),
  ]) as Set<keyof Settings>;
  for (const key of keys) {
    if (!same(a.settings[key], b.settings[key])) fields.push(`settings.${key}`);
  }
  return fields;
}

/** The fields the draft changes. */
function changedFields(draft: Pick<Draft, "base" | "edited">): string[] {
  return differing(draft.base, draft.edited);
}

/** The edits of `draft` on top of `saved`, the host as it is by now. */
function onTopOf(draft: Draft, saved: Host): Rebased {
  const { base, edited } = $state.snapshot(draft) as Draft;
  return rebase(base, edited, saved);
}

/** The same for the draft of the host `id`; null if it has none, or the
 * host is gone. */
function draftNow(id: string): Rebased | null {
  const draft = drafts[id];
  const saved = draft ? savedHost(id) : null;
  return draft && saved ? onTopOf(draft, saved) : null;
}

function savedHost(id: string): Host | null {
  const tree = inventory.workspace?.tree;
  const found = tree ? findHost(tree, id) : null;
  return found ? ($state.snapshot(found) as Host) : null;
}

/** Where hosts went when renamed or moved in the app, so that a save
 * waiting on a rename finds its draft again. */
const movedTo = new Map<string, string>();

// A host renamed or moved (its own rename, the tree, a folder's move)
// keeps its edits under its new id; one deleted loses them, as a new host of
// that id is another device. Listened to from the first edit: this
// module is loaded while inventory's is (they import each other).
let listening = false;
function followHosts() {
  if (listening) return;
  listening = true;
  onHostsMoved((moves, root) => {
    const shown = inventory.workspace?.root === root;
    for (const { from, to } of moves) {
      if (from === to) continue;
      const draft = drafts[from];
      // A host of a workspace left meanwhile is another one, of the same id.
      if (!shown && draft?.workspace !== root) continue;
      // Whatever went from or was edited under `to` before was another host.
      movedTo.delete(to);
      if (drafts[to]?.workspace === root) delete drafts[to];
      movedTo.set(from, to);
      if (!draft) continue;
      const copy = $state.snapshot(draft) as Draft;
      delete drafts[from];
      const saved = shown ? savedHost(to) : null;
      // A name not being edited follows the host's new name.
      const name =
        copy.edited.name === copy.base.name && saved ? saved.name : null;
      drafts[to] = {
        workspace: copy.workspace,
        base: { ...copy.base, id: to, ...(name ? { name } : {}) },
        edited: { ...copy.edited, id: to, ...(name ? { name } : {}) },
        error: copy.error,
        waits: copy.waits,
      };
    }
  });
  onHostsDeleted((gone, root) => {
    for (const [id, draft] of Object.entries(drafts)) {
      if (gone(id) && draft.workspace === root) delete drafts[id];
    }
  });
}

/** The id the host `id` has now, after the moves seen since. */
function current(id: string): string {
  const seen = new Set<string>();
  while (movedTo.has(id) && !seen.has(id)) {
    seen.add(id);
    id = movedTo.get(id)!;
  }
  return id;
}

/** `host`, as it is saved, as the editor shows it: with its draft's edits. */
export function shown(host: Host): Host {
  const draft = drafts[host.id];
  return draft ? onTopOf(draft, $state.snapshot(host) as Host).edited : host;
}

/** What the draft of the host `id` and the host on disk both changed, for
 * the user to choose from before it is saved (#521). */
export function clashes(id: string): HostClash[] {
  return draftNow(id)?.clashes ?? [];
}

/** The user chose between the two sides of a clash of the host `id`. */
export function choose(id: string, clash: string, keep: "mine" | "theirs") {
  const draft = drafts[id];
  const saved = savedHost(id);
  if (!draft || !saved) return;
  const { base, edited } = $state.snapshot(draft) as Draft;
  Object.assign(draft, settleClash(base, edited, saved, clash, keep));
  draft.error = null;
  draft.waits = false;
  if (changedFields(draft).length === 0) delete drafts[id];
}

/** How many fields of the host `id` are edited and not saved. Edits to a
 * host that is gone (deleted, or removed by a git pull) count as none:
 * there is nothing left to save them to, so nothing asks about them. */
export function unsaved(id: string | null): number {
  const draft = id ? draftNow(id) : null;
  return draft ? changedFields(draft).length : 0;
}

/** The hosts with unsaved edits. */
export function hostsWithUnsaved(): string[] {
  return Object.keys(drafts).filter((id) => unsaved(id) > 0);
}

/** Why the last Save of the host `id` failed, if it did. */
export function saveError(id: string): string | null {
  const draft = drafts[id];
  if (!draft?.waits) return draft?.error ?? null;
  // Another pull may have settled them.
  const waiting = clashes(id);
  return waiting.length > 0 ? bothChanged(waiting) : null;
}

/** Edits the host in its draft (made from `host` if there is none). */
export function edit(
  host: Host,
  changes: Partial<Host> | ((current: Host) => Partial<Host>),
) {
  followHosts();
  drafts[host.id] ??= {
    workspace: workspaceHere(),
    base: $state.snapshot(host) as Host,
    edited: $state.snapshot(host) as Host,
    error: null,
    waits: false,
  };
  // A host is here again: one that went from this id was another one.
  movedTo.delete(host.id);
  // Read back through the state, so that changes to it are seen.
  const draft = drafts[host.id];
  const { base, edited: current } = onTopOf(
    draft,
    $state.snapshot(host) as Host,
  );
  const changed = typeof changes === "function" ? changes(current) : changes;
  draft.base = base;
  draft.edited = { ...current, ...changed, id: host.id };
  draft.error = null;
  draft.waits = false;
  // Edited back to what is saved: nothing is left to save.
  if (changedFields(draft).length === 0) delete drafts[host.id];
}

/** Drops the edits of the host `id`. */
export function revert(id: string) {
  delete drafts[id];
}

/** Drops every draft, and where hosts went (another workspace opened: its
 * host of the same id went nowhere). */
export function revertAll() {
  for (const id of Object.keys(drafts)) delete drafts[id];
  movedTo.clear();
}

/**
 * After a save of `written` (the edited host as it was sent): the draft of
 * the host `id` now starts from the host as saved, keeping only the edits
 * made while the save was on its way; with none, it goes.
 */
function settle(id: string, written: Host) {
  const draft = drafts[id];
  if (!draft) return;
  const saved = savedHost(id);
  if (!saved) {
    delete drafts[id];
    return;
  }
  const edited = $state.snapshot(draft.edited) as Host;
  draft.base = saved;
  draft.edited = rebase(written, edited, saved).edited;
  draft.error = null;
  if (changedFields(draft).length === 0) delete drafts[id];
}

/** Why a host is not saved while `clashes` wait for the user's choice. */
function bothChanged(clashes: HostClash[]): string {
  const what = clashes.map(({ label }) => label).join(", ");
  return `changed on disk too: ${what}. Choose in the host's editor which to keep.`;
}

/**
 * Saves the edits of the host `id`: its fields, then its name. Resolves to
 * true once everything is saved; on failure the draft stays, with why.
 * Edits made while it saves stay in the draft, unsaved.
 */
export async function save(id: string): Promise<boolean> {
  if (!drafts[id]) return true;
  const { workspace } = drafts[id];
  let written = $state.snapshot(drafts[id].edited) as Host;
  let nameChanged = false;
  const error = await saveHostOrSay(workspace, id, (saved) => {
    // The edits and the host as they are when their turn to be saved comes.
    const draft = drafts[id];
    if (!draft) return null;
    const now = onTopOf(draft, saved);
    draft.waits = now.clashes.length > 0;
    if (draft.waits) return null;
    draft.base = now.base;
    draft.edited = written = now.edited;
    const fields = changedFields(now);
    nameChanged = fields.includes("name");
    if (fields.every((field) => field === "name")) return null;
    return { ...written, name: saved.name, id: saved.id };
  });
  if (error) {
    if (drafts[id]) Object.assign(drafts[id], { error, waits: false });
    return false;
  }
  if (drafts[id]?.waits) return false;
  if (nameChanged) {
    const error = await renameHostOrSay(workspace, id, written.name);
    if (error) {
      // The other fields are saved: what is left is the name, and any
      // edits made meanwhile.
      settle(id, { ...written, name: savedHost(id)?.name ?? written.name });
      if (drafts[id]) drafts[id].error = error;
      return false;
    }
  }
  settle(current(id), written);
  return true;
}

/** The question about unsaved edits that waits for an answer, if any. */
export const question = $state<{
  current: {
    /** The hosts with unsaved edits. */
    hosts: string[];
    /** The snippets with unsaved changes, by name (asked about on their
     * own, so `hosts` is empty then; see snippetDrafts). */
    snippets: string[];
    /** What the user is doing, as the question says it ("closing the tab"). */
    doing: string;
    /** Saving failed: why, for the dialog to show. */
    error: string | null;
    answer: (choice: "save" | "discard" | "cancel") => void;
  } | null;
}>({ current: null });

/**
 * Before something that would drop or leave the unsaved edits of `hosts`
 * (closing their tab, showing another host, quitting, another workspace):
 * asks whether to save them, discard them or stay. Resolves to false to
 * stay, else to a function that the caller runs once it really goes on:
 * discarded edits are dropped only then, so that a later Cancel (of a
 * session question, say) keeps them. Asks nothing when nothing is unsaved.
 */
export async function settleUnsaved(
  hosts: string[],
  doing: string,
): Promise<false | (() => void)> {
  const pending = hosts.filter((id) => unsaved(id) > 0);
  if (pending.length === 0) return () => {};
  // One question at a time: an earlier one still open is cancelled.
  question.current?.answer("cancel");
  let error: string | null = null;
  for (;;) {
    let asked: ((choice: "save" | "discard" | "cancel") => void) | null = null;
    const choice = await new Promise<"save" | "discard" | "cancel">(
      (answer) => {
        asked = answer;
        question.current = {
          hosts: pending,
          snippets: [],
          doing,
          error,
          answer,
        };
      },
    );
    // A later question may already have taken the slot. Compared by its
    // answer: the state holds a proxy of the question, not the object.
    if (question.current?.answer === asked) question.current = null;
    if (choice === "cancel") return false;
    if (choice === "discard") {
      return () => {
        for (const id of pending) revert(current(id));
      };
    }
    for (const id of pending) await save(current(id));
    const failed = pending.map(current).find((id) => unsaved(id) > 0);
    if (!failed) return () => {};
    // Asked again, with why: the edits stay until saved or discarded.
    error = saveError(failed);
  }
}
