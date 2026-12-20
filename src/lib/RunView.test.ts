// A kept run's tab (#69): a run a schedule started, and one that did not
// run at all, say so (#329).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import RunView from "./RunView.svelte";
import type { RunList, StoredRun } from "./jobs";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

const kept = (over: Partial<StoredRun> = {}): StoredRun => ({
  id: "2026-12-20_02-00-00",
  workspace: "ws-1",
  target: { kind: "folder", path: "Site" },
  step: { kind: "configBackup" },
  started: "2026-12-20T02:00:00.000+01:00",
  ended: "2026-12-20T02:00:00.000+01:00",
  hosts: [],
  skipped: [],
  ...over,
});

async function show(run: StoredRun) {
  shell.answer("job_runs", (): RunList => ({
    runs: [run],
    damaged: [],
    running: [],
  }));
  component = mount(RunView, {
    target: document.body,
    props: { run: run.id, onclose: () => {} },
  });
  await settle();
  flushSync();
}

test("a scheduled run that did not run says which schedule and why", async () => {
  await show(
    kept({
      schedule: "Nightly",
      not_run: "the logins are in the vault, and nobody is there to unlock it",
    }),
  );
  expect(
    document
      .querySelector("[data-run-schedule]")
      ?.getAttribute("data-run-schedule"),
  ).toBe("Nightly");
  expect(document.querySelector("[data-run-not-run]")?.textContent).toContain(
    "Did not run: the logins are in the vault",
  );
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "not run",
  );
});

test("a run started otherwise names no schedule", async () => {
  await show(
    kept({
      hosts: [
        {
          id: "Site/r1.yaml",
          name: "r1",
          address: "192.0.2.1",
          state: { kind: "done" },
          file: "output/Site/r1.txt",
        } as StoredRun["hosts"][number],
      ],
    }),
  );
  expect(document.querySelector("[data-run-details]")).not.toBeNull();
  expect(document.querySelector("[data-run-schedule]")).toBeNull();
  expect(document.querySelector("[data-run-not-run]")).toBeNull();
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "1 done",
  );
});
