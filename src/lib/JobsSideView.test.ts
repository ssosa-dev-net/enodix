// The list of past runs in the Jobs view: what a row says of its saved job
// and its git store, and a run that another program keeps while the view is
// open (#602).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { inventory } from "./inventory.svelte";
import { jobDrafts } from "./jobTabs.svelte";
import JobsSideView from "./JobsSideView.svelte";
import { liveJobs, RUNS_LOOK_MS } from "./jobs.svelte";
import type { RunList, StoredRun } from "./jobs";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
/** The runs kept, as the shell lists them, and their mark. */
let kept: RunList;

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  kept = { runs: [], damaged: [], running: [], mark: "1" };
  shell.answer("job_runs", () => kept);
  shell.answer("job_runs_mark", () => kept.mark);
  shell.answer("activity_day", () => []);
  shell.answer("schedules_list", () => ({
    refused: null,
    vault: false,
    schedules: [],
    checked: null,
  }));
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
  document.body.innerHTML = "";
  vi.useRealTimers();
});

const run = (id: string, over: Partial<StoredRun> = {}): StoredRun => ({
  id,
  workspace: "ws-1",
  target: { kind: "folder", path: "Site" },
  step: { kind: "configBackup" },
  started: "2026-12-20T02:00:00.000+01:00",
  ended: "2026-12-20T02:01:00.000+01:00",
  hosts: [
    {
      id: "Site/r1.yaml",
      name: "r1",
      address: "192.0.2.1",
      state: { kind: "done" },
      file: "output/Site/r1.txt",
    },
  ],
  skipped: [],
  ...over,
});

async function open() {
  component = mount(JobsSideView, { target: document.body });
  await settle();
  flushSync();
}

const row = (id: string) => document.querySelector(`[data-run="${id}"]`);

test("a row names the saved job, and says that the git store was not updated", async () => {
  kept.runs = [
    run("a", {
      saved_job: "Nightly check",
      schedule: "Night",
      step: { kind: "snippet", name: "Show", answers: {}, carryOn: false },
    }),
    run("b", { git_store: { kind: "failed", reason: "no such folder" } }),
    run("c", { git_store: { kind: "unchanged", hosts: 1 } }),
    run("d", {
      saved_job: "Gone",
      step: { kind: "goneJob", name: "Gone" },
      not_run: "the saved job is gone",
      hosts: [],
    }),
  ];
  await open();
  expect(row("a")?.textContent).toContain(
    "saved job Nightly check · schedule Night",
  );
  expect(row("b")?.textContent).toContain("1 done, git store not updated");
  expect(row("b")?.hasAttribute("data-run-git-failed")).toBe(true);
  expect(row("c")?.textContent).not.toContain("git store");
  expect(row("c")?.textContent).not.toContain("saved job");
  // Its title names the job already.
  expect(row("d")?.textContent).toContain("Saved job Gone");
  expect(row("d")?.textContent).not.toContain("· saved job");
});

test("a schedule's run is listed as it comes and as it ends, and nothing is read again otherwise", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  await open();
  const reads = () => shell.called("job_runs").length;
  const look = async () => {
    vi.advanceTimersByTime(RUNS_LOOK_MS);
    await settle();
    flushSync();
  };
  const first = reads();
  await look();
  expect(shell.called("job_runs_mark")).toHaveLength(1);
  expect(reads()).toBe(first);

  kept = {
    ...kept,
    runs: [run("night", { ended: null, schedule: "Night" })],
    running: ["night"],
    mark: "2",
  };
  await look();
  expect(row("night")?.getAttribute("data-run-state")).toBe("running");
  expect(reads()).toBe(first + 1);

  kept = {
    ...kept,
    runs: [run("night", { schedule: "Night" })],
    running: [],
    mark: "3",
  };
  await look();
  expect(row("night")?.getAttribute("data-run-state")).toBe("ended");
  await look();
  expect(reads()).toBe(first + 2);

  // Closed: nobody asks any more.
  unmount(component!);
  component = null;
  const looks = shell.called("job_runs_mark").length;
  await look();
  expect(shell.called("job_runs_mark")).toHaveLength(looks);
});

test("a reading that answers late never replaces a later one", async () => {
  await open();
  const early = pending<RunList>();
  shell.answer("job_runs", () => early.promise);
  liveJobs.revision += 1;
  await settle();
  shell.answer("job_runs", () => ({ ...kept, runs: [run("now")] }));
  liveJobs.revision += 1;
  await settle();
  expect(row("now")).not.toBeNull();
  early.resolve({ ...kept, runs: [run("before")] });
  await settle();
  flushSync();
  expect(row("now")).not.toBeNull();
  expect(row("before")).toBeNull();
});

test("New job starts one on the folder chosen beside it", async () => {
  const view = workspaceView("/ws");
  view.tree.folders = [{ ...view.tree, path: "Site", name: "Site" }];
  inventory.workspace = view;
  await open();
  const select = document.querySelector<HTMLSelectElement>(
    "[name=new-job-folder]",
  )!;
  expect([...select.options].map((option) => option.value)).toEqual([
    "",
    "Site",
  ]);
  select.value = "Site";
  select.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
  document.querySelector<HTMLElement>("[data-new-job-menu]")!.click();
  flushSync();
  const kinds = [...document.querySelectorAll<HTMLElement>("[data-new-job]")];
  expect(kinds.map((entry) => entry.dataset.newJob)).toEqual([
    "run-snippet",
    "back-up",
    "run-script",
    "send-file",
    "fetch-file",
    "enrich",
    "neighbours",
  ]);
  kinds[0].click();
  flushSync();
  expect(
    Object.values(jobDrafts).map(({ kind, target }) => [kind, target]),
  ).toEqual([["snippet", { kind: "folder", path: "Site" }]]);
});
