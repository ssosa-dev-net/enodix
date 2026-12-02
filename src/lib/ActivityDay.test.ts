// Today's activity in the Jobs view (#153): what the core lists, shown as
// it is, with who did it; asking again on Refresh; an error said.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ActivityDay from "./ActivityDay.svelte";
import { liveJobs } from "./jobs.svelte";
import type { ActivityEntry } from "./activity";
import { fakeShell, settle, type FakeShell } from "../test/shell";

const operator = { user: "ana", computer: "NOC-7", app_version: "1.0.0" };

const ENTRIES: ActivityEntry[] = [
  {
    at: "2026-12-02T10:30:00.000+01:00",
    kind: "paste",
    operator,
    what: "paste of 12 lines to 2 sessions",
    hosts: ["r1", "r2"],
  },
  {
    at: "2026-12-02T10:00:00.000+01:00",
    kind: "steps",
    operator,
    what: "snippet Upgrade, steps 1 to 7",
    hosts: ["r1"],
  },
  {
    at: "2026-12-02T09:00:00.000+01:00",
    kind: "run",
    operator: null,
    what: "snippet show on folder Site",
    hosts: ["r1", "r2"],
    outcome: "2 done",
    workspace: "ws",
    run: "2026-12-02_09-00-00",
  },
];

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) void unmount(shown);
  shown = null;
  target.remove();
});

async function open() {
  shown = mount(ActivityDay, { target });
  await settle();
}

const rows = () =>
  [...target.querySelectorAll("[data-activity-entry]")] as HTMLElement[];

test("the day's entries are listed as the core gives them, with who did them", async () => {
  shell.answer("activity_day", () => ENTRIES);
  await open();
  expect(shell.called("activity_day")).toHaveLength(1);
  expect(rows().map((row) => row.dataset.activityKind)).toEqual([
    "paste",
    "steps",
    "run",
  ]);
  expect(rows()[0].querySelector(".title")?.textContent).toBe(
    "paste of 12 lines to 2 sessions",
  );
  expect(rows()[0].querySelector("[data-activity-who]")?.textContent).toContain(
    "Paste",
  );
  expect(rows()[0].querySelector("[data-activity-who]")?.textContent).toContain(
    "ana@NOC-7",
  );
  expect(rows()[0].querySelector("[data-activity-hosts]")?.textContent).toBe(
    "r1, r2",
  );
  // A run kept before operators were recorded says so; a run has its outcome.
  expect(rows()[2].querySelector("[data-activity-who]")?.textContent).toContain(
    "unknown operator",
  );
  expect(rows()[2].querySelector("[data-activity-outcome]")?.textContent).toBe(
    "2 done",
  );
});

test("an empty day says what the list is for", async () => {
  shell.answer("activity_day", () => []);
  await open();
  expect(rows()).toHaveLength(0);
  expect(target.querySelector("[data-activity-empty]")?.textContent).toContain(
    "Nothing was sent",
  );
});

test("Refresh asks the core again", async () => {
  let answer: ActivityEntry[] = [];
  shell.answer("activity_day", () => answer);
  await open();
  expect(rows()).toHaveLength(0);
  answer = ENTRIES;
  (
    target.querySelector("[data-activity-refresh]") as HTMLButtonElement
  ).click();
  await settle();
  expect(shell.called("activity_day")).toHaveLength(2);
  expect(rows()).toHaveLength(3);
});

test("a refusal is shown", async () => {
  shell.answer("activity_day", () => {
    throw "the activity cannot be read";
  });
  await open();
  expect(target.querySelector("[data-activity-error]")?.textContent).toContain(
    "cannot be read",
  );
});

test("it asks again when a job starts or ends", async () => {
  shell.answer("activity_day", () => []);
  await open();
  expect(shell.called("activity_day")).toHaveLength(1);
  // What the jobs store does when a job starts, and again when it ends.
  liveJobs.revision += 1;
  await settle();
  expect(shell.called("activity_day")).toHaveLength(2);
  liveJobs.revision += 1;
  await settle();
  expect(shell.called("activity_day")).toHaveLength(3);
});

test("it asks again when the window is focused again", async () => {
  shell.answer("activity_day", () => []);
  await open();
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(shell.called("activity_day")).toHaveLength(2);
});
