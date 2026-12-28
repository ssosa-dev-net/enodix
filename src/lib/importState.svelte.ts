// What the import views (CSV, SSH config, Nornir, another tool's sessions)
// have in common: from the first step to the preview, the existing hosts
// ticked to be replaced, and the report.

import { untrack } from "svelte";
import { inventory, reveal } from "./inventory.svelte";
import { closesWithWorkspace } from "./leftBehind.svelte";
import { readAgain } from "./readAgain";
import {
  allFolders,
  type ImportReport,
  type PreviewOutcome,
} from "./workspace";

interface Options<Step, Preview> {
  /** The steps before the preview, the first one first. */
  steps: [Step, ...Step[]];
  /** Whose hosts are imported, in words. */
  from: () => string;
  /** The folder it was last opened on. */
  folder: () => string;
  /** One per host or row of the file. */
  rows: (preview: Preview) => { outcome: PreviewOutcome }[];
}

/** The state of one import view. Make it during component setup. */
export class ImportState<Step extends string, Preview> {
  step: Step | "preview" | "report" = $state()!;
  /** The folder the hosts go to. */
  target = $state("");
  preview = $state<Preview | null>(null);
  /** Existing hosts the user confirmed to replace, by id. */
  replace = $state<Record<string, boolean>>({});
  report = $state<ImportReport | null>(null);
  error = $state<string | null>(null);
  busy = $state(false);
  /** Whether the hosts are being written: nothing is lost then. */
  #importing = $state(false);

  readonly folders = $derived(
    inventory.workspace
      ? allFolders(inventory.workspace.tree).map((f) => f.path)
      : [],
  );
  #steps: string[] = [];
  #rowsOf: Options<Step, Preview>["rows"] = () => [];
  readonly #rows = $derived(
    this.preview === null ? [] : this.#rowsOf(this.preview),
  );
  readonly existing = $derived(
    this.#rows.flatMap(({ outcome }) =>
      outcome.kind === "exists" ? [outcome.id] : [],
    ),
  );
  readonly confirmed = $derived(this.existing.filter((id) => this.replace[id]));
  readonly counts = $derived.by(() => {
    const count = { create: 0, exists: 0, skip: 0, fail: 0 };
    for (const { outcome } of this.#rows) count[outcome.kind] += 1;
    return count;
  });
  /** Chosen for the file read, and not imported yet: asked about before
   * something else closes the tab. A field, since a private state read by a
   * derived of the constructor is not followed. */
  readonly #halfDone = $derived(
    !this.#importing && this.step !== this.#steps[0] && this.step !== "report",
  );

  constructor({ steps, from, folder, rows }: Options<Step, Preview>) {
    this.#steps = steps;
    this.#rowsOf = rows;
    this.step = steps[0];
    this.target = untrack(folder);

    closesWithWorkspace(
      () =>
        this.#halfDone ? `what you chose for the import from ${from()}` : null,
      () => this.#halfDone,
      "tab",
    );

    // Opened again on another folder: that folder becomes the target, unless
    // a preview (made for the target it shows) is on screen.
    $effect(() => {
      const opened = folder();
      untrack(() => {
        if (this.#steps.includes(this.step)) this.target = opened;
      });
    });
  }

  async attempt(action: () => Promise<void>) {
    if (this.busy) return;
    this.busy = true;
    this.error = null;
    try {
      await action();
    } catch (reason) {
      this.error = String(reason);
    } finally {
      this.busy = false;
    }
  }

  /** Shows what importing would do, nothing ticked yet. */
  show(preview: Preview) {
    this.preview = preview;
    this.replace = {};
    this.step = "preview";
  }

  /** What reads the preview again, after a profile was named; the ticks are
   * kept. */
  refresher(read: () => Promise<Preview>): () => void {
    const previewing = readAgain(async () => {
      this.preview = await read();
    });
    return () => {
      if (this.busy) previewing.changed();
      else void this.attempt(previewing.run);
    };
  }

  /** Imports with `write`, and shows its report. */
  run(write: () => Promise<ImportReport>) {
    return this.attempt(async () => {
      this.#importing = true;
      try {
        this.report = await write();
        if (this.target) reveal(this.target, true);
        this.step = "report";
      } finally {
        this.#importing = false;
      }
    });
  }

  /** Ticks or unticks every existing host. */
  replaceAll(on: boolean) {
    this.replace = Object.fromEntries(this.existing.map((id) => [id, on]));
  }
}
