// The Files tab's row for a folder run (#165): what is counted while it
// runs, the total when something failed at the start, and a run that always
// ends.

import { expect, test } from "vitest";
import type { FolderStarted, FolderSummary, TransferState } from "./files";
import {
  ended,
  finish,
  left,
  newFolderRun,
  noteStarted,
  noteState,
  running,
} from "./folderRun";

const done: TransferState = {
  kind: "done",
  bytes: 5,
  hashes: null,
  size: "0 B",
  checked: true,
} as unknown as TransferState;
const failed = (reason: string) =>
  ({ kind: "failed", reason }) as unknown as TransferState;

const started = (ids: number[], early = 0): FolderStarted => ({
  run: 7,
  added: ids.map((id) => ({
    id,
    direction: "upload",
    name: `top/f${id}`,
    remote: "",
    local: "",
    savedAs: null,
    resumeNote: null,
  })),
  failures: Array.from({ length: early }, (_, at) => ({
    path: `top/early${at}`,
    reason: "the folder could not be made",
  })),
  failureCount: early,
});

test("a transfer is counted once, when it is over", () => {
  const run = newFolderRun("top", 3);
  const names = new Map<number, string>();
  expect(noteState(run, 1, { kind: "waiting" }, names)).toBe(false);
  expect(noteState(run, 1, done, names)).toBe(true);
  expect(noteState(run, 1, done, names)).toBe(false);
  expect(noteState(run, 2, failed("no room"), names)).toBe(true);
  expect(
    noteState(
      run,
      3,
      { kind: "cancelled", partial: "", resumable: false },
      names,
    ),
  ).toBe(true);
  expect([run.done, run.failed, run.cancelled]).toEqual([1, 1, 1]);
  expect(ended(run)).toBe(3);
  expect(left(run)).toBe(0);
});

test("a copy left out because its target changed counts as skipped, not failed", () => {
  const run = newFolderRun("top", 2, "sync");
  const names = new Map<number, string>();
  const leftOut = {
    kind: "failed",
    reason: "a.txt changed since the comparison: not copied",
    leftOut: true,
  } as unknown as TransferState;
  noteState(run, 1, leftOut, names);
  noteState(run, 2, done, names);
  expect([run.done, run.failed, run.skipped]).toEqual([1, 0, 1]);
  expect(run.failures).toEqual([]);
  expect(ended(run)).toBe(2);
  expect(left(run)).toBe(0);
});

test("failures at the start are in the total once, not on top of it", () => {
  const run = newFolderRun("top", 5);
  const names = new Map<number, string>();
  noteStarted(run, started([1, 2, 3], 2), names);
  // Five items in all: three transfers and two that failed at the start.
  expect(run.total).toBe(5);
  expect(run.failed).toBe(2);
  expect(left(run)).toBe(3);
  noteState(run, 1, done, names);
  noteState(run, 2, done, names);
  noteState(run, 3, done, names);
  expect(left(run)).toBe(0);
  expect(ended(run)).toBe(run.total);
});

test("a failure seen before the start's answer gets its path afterwards", () => {
  const run = newFolderRun("top", 2);
  const names = new Map<number, string>();
  noteState(run, 1, failed("refused"), names);
  expect(run.failures[0].path).toBe("");
  noteStarted(run, started([1, 2]), names);
  expect(run.failures[0].path).toBe("top/f1");
});

test("a run with no summary from the core still ends, with what it counted", () => {
  const run = newFolderRun("top", 2);
  const names = new Map<number, string>();
  noteStarted(run, started([1, 2]), names);
  noteState(run, 1, done, names);
  noteState(run, 2, failed("refused"), names);
  expect(running(run)).toBe(true);
  finish(run, null);
  expect(running(run)).toBe(false);
  expect(run.summary).toMatchObject({
    done: 1,
    failedCount: 1,
    cancelled: 0,
    failed: [{ path: "top/f2", reason: "refused" }],
  });
});

test("the core's summary replaces what was counted", () => {
  const run = newFolderRun("top", 1);
  const summary: FolderSummary = {
    done: 4,
    bytes: 9,
    failed: [],
    failedCount: 0,
    cancelled: 0,
    skipped: [],
    skippedCount: 0,
    renamed: [],
    renamedCount: 0,
    deleted: 0,
    deletesHeld: null,
  };
  finish(run, summary);
  expect(run.summary).toBe(summary);
});

test("only the first failures are kept while it runs", () => {
  const run = newFolderRun("top", 300);
  const names = new Map<number, string>();
  for (let id = 0; id < 300; id += 1) noteState(run, id, failed("x"), names);
  expect(run.failed).toBe(300);
  expect(run.failures).toHaveLength(200);
});
