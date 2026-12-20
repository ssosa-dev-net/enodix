// Today's activity in the Jobs view (#153): what the core lists, shown as
// it is, with who did it; asking again on Refresh; an error said.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ActivityDay from "./ActivityDay.svelte";
import { liveJobs } from "./jobs.svelte";
import type { ActivityEntry } from "./activity";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";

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
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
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

test("a log that could not be closed is listed with its file, and a user name from the environment is marked", async () => {
  shell.answer("activity_day", () => [
    {
      at: "2026-12-02T11:00:00.000+01:00",
      kind: "log",
      operator: { ...operator, user_from_environment: true },
      what: "session log not closed: it was not finished writing when the session closed",
      hosts: ["r1"],
      outcome: "C:/logs/r1/2026-12-02_10-00-00.log",
    },
  ]);
  await open();
  expect(rows()[0].dataset.activityKind).toBe("log");
  const who = rows()[0].querySelector("[data-activity-who]")?.textContent;
  expect(who).toContain("Session log");
  expect(who).toContain("ana@NOC-7 (user name from the environment)");
  expect(rows()[0].querySelector("[data-activity-outcome]")?.textContent).toBe(
    "C:/logs/r1/2026-12-02_10-00-00.log",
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
  expect(
    target.querySelector<HTMLElement>("[data-activity]")?.dataset
      .activityAnswers,
  ).toBe("2");
});

test("a refusal is shown", async () => {
  shell.answer("activity_day", () => {
    throw "the activity cannot be read";
  });
  await open();
  expect(target.querySelector("[data-activity-error]")?.textContent).toContain(
    "cannot be read",
  );
  expect(target.textContent).not.toContain("Loading");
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

test("a slow older answer landing after a newer one is dropped", async () => {
  const slow = pending<ActivityEntry[]>();
  let calls = 0;
  shell.answer("activity_day", () => (++calls === 1 ? slow.promise : ENTRIES));
  await open();
  // The second request answers at once; the first is still out.
  (
    target.querySelector("[data-activity-refresh]") as HTMLButtonElement
  ).click();
  await settle();
  expect(rows()).toHaveLength(3);
  slow.resolve([]);
  await settle();
  expect(rows()).toHaveLength(3);
});

test("it asks again when the window becomes visible, not when it hides", async () => {
  shell.answer("activity_day", () => []);
  await open();
  let state = "hidden";
  vi.spyOn(document, "visibilityState", "get").mockImplementation(
    () => state as DocumentVisibilityState,
  );
  document.dispatchEvent(new Event("visibilitychange"));
  await settle();
  expect(shell.called("activity_day")).toHaveLength(1);
  state = "visible";
  document.dispatchEvent(new Event("visibilitychange"));
  await settle();
  expect(shell.called("activity_day")).toHaveLength(2);
});

test("it asks again when the date rolls over while open, and only then", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  vi.setSystemTime(new Date(2026, 11, 2, 23, 58));
  shell.answer("activity_day", () => []);
  await open();
  expect(shell.called("activity_day")).toHaveLength(1);
  // A minute later it is still the same day.
  await vi.advanceTimersByTimeAsync(60_000);
  expect(shell.called("activity_day")).toHaveLength(1);
  // Past midnight the next check fetches again.
  await vi.advanceTimersByTimeAsync(120_000);
  expect(shell.called("activity_day")).toHaveLength(2);
  // And not again on the same new day.
  await vi.advanceTimersByTimeAsync(120_000);
  expect(shell.called("activity_day")).toHaveLength(2);
});
