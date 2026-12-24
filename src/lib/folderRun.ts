// The Files tab's row for a folder run (#165): counted while its files end,
// replaced by the core's summary when they all have. The counting is here,
// not in the component, so that it can be tested alone.

import type {
  FolderFailure,
  FolderStarted,
  FolderSummary,
  TransferState,
} from "./files";

/** Failures kept while a folder runs; the core's summary says the rest. */
const FAILURES_KEPT = 200;

export interface FolderRun {
  name: string;
  /** A folder sent or fetched, or a synchronisation. */
  kind: "folder" | "sync";
  /** The core's id for the run, once started. */
  run: number | null;
  /** Files and folders to go, as far as known. */
  total: number;
  done: number;
  failed: number;
  cancelled: number;
  /** Copies left out because their target changed (#359). */
  skipped: number;
  /** The first failures seen while it ran. */
  failures: { id: number; path: string; reason: string }[];
  /** Null while it runs; never null once it is over. */
  summary: FolderSummary | null;
  /** Failures and skipped entries listed beyond the first few. */
  expanded: boolean;
  /** Transfers already counted as ended. */
  counted: Set<number>;
}

export function newFolderRun(
  name: string,
  total: number,
  kind: "folder" | "sync" = "folder",
): FolderRun {
  return {
    name,
    kind,
    run: null,
    total,
    done: 0,
    failed: 0,
    cancelled: 0,
    skipped: 0,
    failures: [],
    summary: null,
    expanded: false,
    counted: new Set(),
  };
}

export const ended = (run: FolderRun) =>
  run.done + run.failed + run.cancelled + run.skipped;

/** How many have not ended yet. */
export const left = (run: FolderRun) => Math.max(0, run.total - ended(run));

/** Whether the run is going: not summarised yet. */
export const running = (run: FolderRun | null) =>
  run !== null && run.summary === null;

const isOver = (state: TransferState) =>
  state.kind === "done" ||
  state.kind === "failed" ||
  state.kind === "cancelled";

/** Counts a transfer's new state once it is over; `names` says which file
 * it is. Returns whether it was counted now. */
export function noteState(
  run: FolderRun,
  id: number,
  state: TransferState,
  names: Map<number, string>,
): boolean {
  if (!isOver(state) || run.counted.has(id)) return false;
  run.counted.add(id);
  if (state.kind === "done") run.done += 1;
  else if (state.kind === "cancelled") run.cancelled += 1;
  else if (state.kind === "failed" && state.leftOut) run.skipped += 1;
  else {
    run.failed += 1;
    if (run.failures.length < FAILURES_KEPT)
      run.failures.push({
        id,
        path: names.get(id) ?? "",
        reason: "reason" in state ? state.reason : "it did not go",
      });
  }
  return true;
}

/** What the core said on starting: the run's id, the transfers and what
 * failed before any byte moved. The total is both together, so a failure
 * at the start is counted once, not on top of a total that never had it. */
export function noteStarted(
  run: FolderRun,
  started: FolderStarted,
  names: Map<number, string>,
) {
  run.run = started.run;
  run.total = started.added.length + started.failureCount;
  for (const each of started.added) names.set(each.id, each.name);
  for (const each of run.failures)
    if (!each.path) each.path = names.get(each.id) ?? "";
  run.failed += started.failureCount;
  for (const each of started.failures)
    if (run.failures.length < FAILURES_KEPT)
      run.failures.push({ id: -1, ...each });
}

/** What the run knew itself, for when the core has no summary to give (the
 * run was already summarised, or the call failed): the row ends all the
 * same. */
export function ownSummary(run: FolderRun): FolderSummary {
  const failed: FolderFailure[] = run.failures.map(({ path, reason }) => ({
    path,
    reason,
  }));
  return {
    done: run.done,
    bytes: 0,
    failed,
    failedCount: run.failed,
    cancelled: run.cancelled,
    skipped: [],
    skippedCount: run.skipped,
    renamed: [],
    renamedCount: 0,
    deleted: 0,
    deletesHeld: null,
  };
}

/** Ends the run with the core's summary, or its own when there is none. */
export function finish(run: FolderRun, summary: FolderSummary | null) {
  run.summary = summary ?? ownSummary(run);
}
