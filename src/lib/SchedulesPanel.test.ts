// The Schedules panel of the Jobs view (#329): what each schedule says
// (when it runs, next due, last run), setting one only after its plan is
// shown, a plan shown again once what it depends on changes, and what the
// panel says when schedules cannot be set here or the logins are in the
// vault.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import SchedulesPanel from "./SchedulesPanel.svelte";
import type { JobPlan, StoredRun } from "./jobs";
import type { WorkspaceView } from "./workspace";
import { inventory } from "./inventory.svelte";
import { openForms, unsavedForms } from "./leftBehind.svelte";
import { scheduleNotice } from "./scheduleNotice.svelte";
import {
  lastOutcome,
  nextDueText,
  type Schedule,
  type SchedulePlan,
  type SchedulesView,
} from "./schedules";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
import { rootAt } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = {
    root: "C:/ws",
    saved_jobs: [
      {
        name: "Greet",
        step: { kind: "snippet", name: "Hello" },
        target: { kind: "folder", path: "Site" },
      },
    ],
    filters: [],
  } as unknown as WorkspaceView;
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
  document.body.innerHTML = "";
});

const nightly = (over: Partial<Schedule> = {}): Schedule => ({
  id: "0123456789abcdef",
  name: "Nightly",
  workspace: rootAt("C:/ws"),
  work: { kind: "savedJob", name: "Greet" },
  limit: { kind: "all" },
  when: { kind: "daily", at: "02:00" },
  digest: "ab".repeat(32),
  production: false,
  guarded: false,
  allowSkipped: false,
  since: "2026-12-20",
  reviewed: "2026-12-20T10:00:00+01:00",
  whenText: "every day at 02:00",
  nextDue: {
    at: "2026-12-21T02:00:00+01:00",
    clock: "2026-12-21 02:00",
  },
  folder: "here",
  ...over,
});

const listed = (over: Partial<SchedulesView> = {}): SchedulesView => ({
  refused: null,
  vault: false,
  schedules: [],
  checked: null,
  ...over,
});

const run = (over: Partial<StoredRun>): StoredRun => ({
  id: "2026-12-20_02-00-00",
  workspace: "ws-1",
  target: { kind: "folder", path: "Site" },
  step: { kind: "configBackup" },
  started: "2026-12-20T02:00:00.000+01:00",
  ended: "2026-12-20T02:00:05.000+01:00",
  hosts: [],
  skipped: [],
  ...over,
});

const shownPlan = (over: Partial<JobPlan> = {}): SchedulePlan => ({
  target: { kind: "folder", path: "Site" },
  digest: "cd".repeat(32),
  vault: false,
  plan: {
    step: { kind: "snippet", name: "Hello", answers: {} },
    hosts: [
      {
        id: "Site/r1.yaml",
        name: "r1",
        address: "192.0.2.1",
        environment: null,
        platform: "frr",
        lines: [{ kind: "line", text: "echo hello" }],
      },
    ],
    skipped: [
      {
        id: "Site/core.yaml",
        name: "core",
        reason: { kind: "production" },
        message: "a production host",
      },
    ],
    production: [],
    missingVariables: [],
    defaultParallel: 10,
    settings: {},
    unapprovedPlatforms: [],
    ...over,
  } as unknown as JobPlan,
});

async function show(view: SchedulesView, runs: StoredRun[] = []) {
  shell.answer("schedules_list", () => view);
  component = mount(SchedulesPanel, {
    target: document.body,
    props: { runs },
  });
  await settle();
  flushSync();
}

function click(selector: string) {
  const element = document.querySelector<HTMLElement>(selector);
  expect(element, selector).not.toBeNull();
  element!.click();
}

test("its form counts as not saved once something is changed", async () => {
  await show(listed({ schedules: [nightly()] }));
  click("[data-schedule-new]");
  flushSync();
  expect(openForms()).toEqual(["the form for a new schedule"]);
  expect(unsavedForms()).toEqual([]);

  const name = document.querySelector<HTMLInputElement>(
    "[data-schedule-name]",
  )!;
  name.value = "Weekly";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
  expect(unsavedForms()).toEqual(["the form for a new schedule"]);

  click("[data-schedule-cancel]");
  flushSync();
  expect(unsavedForms()).toEqual([]);
});

test("a schedule shows when it runs, when it is next due and how its last run went", async () => {
  await show(listed({ schedules: [nightly()] }), [
    run({
      schedule: "Nightly",
      not_run:
        "the plan is not the one reviewed for this schedule (expected digest ab, now cd): nothing was run; review it again",
    }),
  ]);
  const row = document.querySelector("[data-schedule='0123456789abcdef']")!;
  expect(row.textContent).toContain("Greet on every host");
  expect(row.textContent).toContain("every day at 02:00");
  expect(
    row
      .querySelector("[data-schedule-next]")
      ?.getAttribute("data-schedule-next"),
  ).toBe("2026-12-21 02:00");
  expect(
    row
      .querySelector("[data-schedule-last]")
      ?.getAttribute("data-schedule-last"),
  ).toBe("notRun");
  expect(row.querySelector("[data-schedule-needs-review]")).not.toBeNull();
});

test("a time the clock skips is said as set, and a schedule that has not run says so", async () => {
  await show(
    listed({
      schedules: [
        nightly({
          nextDue: { at: null, clock: "2027-03-28 02:30", skipped: true },
        }),
      ],
    }),
  );
  const next = document.querySelector("[data-schedule-next]")!;
  expect(next.hasAttribute("data-schedule-skipped")).toBe(true);
  expect(next.textContent).toContain(
    "2027-03-28 02:30, a time the clock skips",
  );
  expect(
    document
      .querySelector("[data-schedule-last]")
      ?.getAttribute("data-schedule-last"),
  ).toBe("none");
});

test("a schedule is set only after its plan is shown, with that plan's digest", async () => {
  await show(listed());
  click("[data-schedule-new]");
  flushSync();
  expect(document.querySelector("[data-schedule-save]")).toBeNull();
  const name = document.querySelector<HTMLInputElement>(
    "[data-schedule-name]",
  )!;
  name.value = "Nightly";
  name.dispatchEvent(new Event("input"));
  shell.answer("schedule_plan", () => shownPlan());
  click("[data-schedule-review]");
  await settle();
  flushSync();
  expect(shell.called("schedule_plan")[0].args).toEqual({
    workspace: "C:/ws",
    work: { kind: "savedJob", name: "Greet" },
    limit: { kind: "all" },
    production: false,
    guarded: false,
  });
  expect(
    document
      .querySelector("[data-schedule-plan]")
      ?.getAttribute("data-schedule-plan"),
  ).toBe("1");
  expect(document.querySelector("[data-schedule-plan]")?.textContent).toContain(
    "10 at a time",
  );
  expect(
    document.querySelector("[data-schedule-plan-production]")?.textContent,
  ).toContain("core");
  expect(document.querySelector("[data-schedule-digest]")?.textContent).toBe(
    "cd".repeat(32),
  );

  shell.answer("schedule_set", () => nightly());
  shell.answer("schedules_list", () => listed({ schedules: [nightly()] }));
  click("[data-schedule-save]");
  await settle();
  flushSync();
  const set = shell.called("schedule_set")[0].args.schedule as Record<
    string,
    unknown
  >;
  expect(set.name).toBe("Nightly");
  expect(set.digest).toBe("cd".repeat(32));
  expect(set.when).toEqual({ kind: "daily", at: "02:00" });
  expect(document.querySelector("[data-schedule-form]")).toBeNull();
  expect(
    document.querySelector("[data-schedule='0123456789abcdef']"),
  ).not.toBeNull();
});

test("the review shows every line each host is sent, and what a file job moves", async () => {
  await show(listed());
  const review = async (over: Partial<JobPlan>) => {
    click("[data-schedule-new]");
    flushSync();
    shell.answer("schedule_plan", () => shownPlan(over));
    click("[data-schedule-review]");
    await settle();
    flushSync();
    const sent = [
      ...document.querySelectorAll("[data-schedule-plan-sent]"),
    ].map((each) => each.textContent!.replace(/\s+/g, " ").trim());
    click("[data-schedule-cancel]");
    flushSync();
    return sent;
  };
  const host = (name: string, over: object) =>
    ({ id: `${name}.yaml`, name, address: "192.0.2.1", ...over }) as never;
  const lines = [
    { kind: "line", text: "show clock" },
    { kind: "line", text: "relo\u202Ead" },
  ];
  const guarded = [{ number: 2 }];
  expect(
    await review({
      hosts: [
        host("r1", { lines, guarded }),
        host("r2", { lines, guarded }),
        host("r3", { lines: [lines[0]] }),
      ],
    }),
  ).toEqual(["r1, r2 show clock relo\\u{202E}ad guarded", "r3 show clock"]);
  expect(
    await review({
      file: { name: "ios.bin", size: 2048 },
      hosts: [host("r1", { destination: "flash:/ios.bin" })],
    }),
  ).toEqual(["Every host Gets the file ios.bin (2.0 KiB) as flash:/ios.bin"]);
  expect(
    await review({
      hosts: [host("r1", { fetchFrom: "flash:/log", fetchInto: "C:/in" })],
    }),
  ).toEqual(["Every host flash:/log is fetched into C:/in"]);
});

test("saying yes to production hosts shows the plan again before it can be set", async () => {
  await show(listed());
  click("[data-schedule-new]");
  flushSync();
  shell.answer("schedule_plan", () => shownPlan());
  click("[data-schedule-review]");
  await settle();
  flushSync();
  expect(document.querySelector("[data-schedule-save]")).not.toBeNull();
  click("[data-schedule-production]");
  flushSync();
  expect(document.querySelector("[data-schedule-plan]")).toBeNull();
  expect(document.querySelector("[data-schedule-save]")).toBeNull();
  expect(document.querySelector("[data-schedule-review]")).not.toBeNull();
});

test("a refusal to set it is shown in the form", async () => {
  await show(listed());
  click("[data-schedule-new]");
  flushSync();
  const name = document.querySelector<HTMLInputElement>(
    "[data-schedule-name]",
  )!;
  name.value = "Nightly";
  name.dispatchEvent(new Event("input"));
  shell.answer("schedule_plan", () => shownPlan());
  click("[data-schedule-review]");
  await settle();
  flushSync();
  shell.answer("schedule_set", () => {
    throw 'the system\'s scheduler did not take the schedule "Nightly": Access is denied.';
  });
  click("[data-schedule-save]");
  await settle();
  flushSync();
  expect(
    document.querySelector("[data-schedule-error]")?.textContent,
  ).toContain("Access is denied.");
  expect(document.querySelector("[data-schedule-form]")).not.toBeNull();
});

test("a copy that cannot set schedules says why and offers no new one", async () => {
  await show(
    listed({
      refused:
        "this copy of the app is not installed (a portable copy or an AppImage can move): install the app to set schedules",
    }),
  );
  expect(
    document.querySelector("[data-schedules-refused]")?.textContent,
  ).toContain("not installed");
  expect(document.querySelector("[data-schedule-new]")).toBeNull();
});

test("logins in the vault are said, and what the start found can be dismissed", async () => {
  await show(
    listed({
      vault: true,
      schedules: [nightly()],
      checked: {
        registeredAgain: [
          { workspace: "ws-1", id: "0123456789abcdef", name: "Nightly" },
        ],
        updated: [],
        removed: ["fedcba9876543210"],
        workspaceGone: [],
        failed: [],
      },
    }),
  );
  expect(
    document.querySelector("[data-schedules-vault]")?.textContent,
  ).toContain("nobody is there to unlock it");
  const checked = document.querySelector("[data-schedules-checked]")!;
  expect(checked.textContent).toContain(
    "Registered again (their task was gone): Nightly.",
  );
  expect(checked.textContent).toContain(
    "Removed 1 task no schedule has any more.",
  );
  shell.answer("schedules_list", () => listed({ schedules: [nightly()] }));
  click("[data-schedules-checked-dismiss]");
  await settle();
  flushSync();
  expect(shell.called("schedules_check_dismiss")).toHaveLength(1);
  expect(document.querySelector("[data-schedules-checked]")).toBeNull();
});

test("removing a schedule asks first", async () => {
  await show(listed({ schedules: [nightly()] }));
  click("[data-schedule-remove='0123456789abcdef']");
  flushSync();
  expect(shell.called("schedule_remove")).toHaveLength(0);
  shell.answer("schedule_remove", () => null);
  shell.answer("schedules_list", () => listed());
  click("[data-schedule-confirm-remove='0123456789abcdef']");
  await settle();
  flushSync();
  expect(shell.called("schedule_remove")[0].args).toEqual({
    workspace: "C:/ws",
    id: "0123456789abcdef",
  });
  expect(document.querySelector("[data-schedules-empty]")).not.toBeNull();
});

test("a schedule of another copy of the workspace is listed as such, and one whose folder was left is moved here only when asked", async () => {
  await show(
    listed({
      schedules: [
        nightly({ folder: "other", workspace: rootAt("D:/their-copy") }),
        nightly({
          id: "fedcba9876543210",
          name: "Weekly",
          folder: "left",
          workspace: rootAt("C:/old-place"),
        }),
      ],
    }),
  );
  expect(shell.called("schedule_move_here")).toHaveLength(0);
  const other = document.querySelector("[data-schedule='0123456789abcdef']")!;
  expect(other.getAttribute("data-schedule-folder")).toBe("other");
  expect(
    other.querySelector("[data-schedule-elsewhere='other']")?.textContent,
  ).toContain("D:/their-copy");
  expect(other.querySelector("[data-schedule-edit]")).toBeNull();
  expect(other.querySelector("[data-schedule-move-here]")).toBeNull();
  expect(other.querySelector("[data-schedule-remove]")).not.toBeNull();

  const left = document.querySelector("[data-schedule='fedcba9876543210']")!;
  const leftLine = left
    .querySelector("[data-schedule-elsewhere='left']")
    ?.textContent?.replace(/\s+/g, " ");
  expect(leftLine).toContain("C:/old-place");
  expect(leftLine).toContain("can't be found or holds another workspace");
  expect(leftLine).toContain("until it is back or you run it here");
  expect(left.querySelector("[data-schedule-edit]")).toBeNull();
  shell.answer("schedule_move_here", () =>
    nightly({ id: "fedcba9876543210", name: "Weekly" }),
  );
  shell.answer("schedules_list", () =>
    listed({
      schedules: [
        nightly({ folder: "other", workspace: rootAt("D:/their-copy") }),
        nightly({ id: "fedcba9876543210", name: "Weekly" }),
      ],
    }),
  );
  click("[data-schedule-move-here='fedcba9876543210']");
  await settle();
  flushSync();
  expect(shell.called("schedule_move_here")[0].args).toEqual({
    workspace: "C:/ws",
    id: "fedcba9876543210",
  });
  const moved = document.querySelector("[data-schedule='fedcba9876543210']")!;
  expect(moved.getAttribute("data-schedule-folder")).toBe("here");
  expect(moved.querySelector("[data-schedule-edit]")).not.toBeNull();
  expect(document.querySelector("[data-schedules-error]")).toBeNull();
});

test("the last outcome is the newest run that names the schedule", () => {
  const runs = [
    run({ id: "b", schedule: "Other" }),
    run({
      id: "a",
      schedule: "Nightly",
      hosts: [
        { id: "r1", state: { kind: "done" } },
        { id: "r2", state: { kind: "failed", reason: "timeout" } },
      ] as unknown as StoredRun["hosts"],
    }),
  ];
  const last = lastOutcome(nightly(), runs)!;
  expect(last.run.id).toBe("a");
  expect(last.kind).toBe("failed");
  expect(last.text).toBe("1 done, 1 failed");
  const held = run({
    schedule: "Nightly",
    hosts: [
      { id: "r1", state: { kind: "notTried", reason: "r1 refused it" } },
      { id: "r2", state: { kind: "notTried", reason: "r1 refused it" } },
    ] as unknown as StoredRun["hosts"],
  });
  // #488: a password refused last time is not sent again by itself.
  expect(lastOutcome(nightly(), [held])).toMatchObject({
    kind: "failed",
    text: "0 done, 2 not tried",
  });
  expect(lastOutcome(nightly({ name: "Weekly" }), runs)).toBeNull();
  expect(nextDueText(null)).toBe("never");
});

test("hosts left out are counted, as a warning unless the schedule allows them (#532)", async () => {
  const partial = run({
    schedule: "Nightly",
    hosts: [1, 2, 3].map((n) => ({
      id: `r${n}`,
      state: { kind: "done" },
    })) as unknown as StoredRun["hosts"],
    skipped: Array.from({ length: 497 }, (_, n) => ({
      id: `p${n}`,
      name: `p${n}`,
      reason: "it is marked production",
    })),
  });
  await show(listed({ schedules: [nightly()] }), [partial]);
  const last = document.querySelector("[data-schedule-last]")!;
  expect(last.textContent).toBe("Last: 3 done, 497 left out");
  expect(last.getAttribute("data-schedule-last")).toBe("leftOut");
  expect(lastOutcome(nightly({ allowSkipped: true }), [partial])).toMatchObject(
    { kind: "ok", text: "3 done, 497 left out" },
  );
  // A host that failed says more.
  const failed = {
    ...partial,
    hosts: [
      ...partial.hosts,
      { id: "r4", state: { kind: "failed", reason: "timeout" } },
    ],
  } as unknown as StoredRun;
  expect(lastOutcome(nightly(), [failed])).toMatchObject({
    kind: "failed",
    text: "3 done, 1 failed, 497 left out",
  });
});

test("a git store that failed is a failure of the run (#532)", () => {
  const backup = (git_store: StoredRun["git_store"]) =>
    run({
      schedule: "Nightly",
      hosts: [
        { id: "r1", state: { kind: "done" } },
      ] as unknown as StoredRun["hosts"],
      git_store,
    });
  // Allowing hosts left out allows nothing else.
  expect(
    lastOutcome(nightly({ allowSkipped: true }), [
      backup({ kind: "failed", reason: "not a repository" }),
    ]),
  ).toMatchObject({ kind: "failed", text: "1 done, the git store failed" });
  expect(
    lastOutcome(nightly(), [backup({ kind: "unchanged", hosts: 1 })]),
  ).toMatchObject({ kind: "ok", text: "1 done" });
});

test("a schedule whose saved job is gone says so (#532)", async () => {
  await show(listed({ schedules: [nightly()] }), [
    run({
      schedule: "Nightly",
      step: { kind: "goneJob", name: "Greet" },
      target: { kind: "hosts", ids: [] },
      not_run: 'the workspace has no saved job "Greet" now',
    }),
  ]);
  const last = document.querySelector("[data-schedule-last]")!;
  expect(last.getAttribute("data-schedule-last")).toBe("notRun");
  expect(last.textContent).toContain('no saved job "Greet"');
});

test("an older list that answers last is dropped, and one after the workspace closed", async () => {
  await show(listed());
  const answers: Pending<SchedulesView>[] = [];
  shell.answer("schedules_list", () => {
    answers.push(pending<SchedulesView>());
    return answers[answers.length - 1].promise;
  });
  const shown = () => document.body.textContent!.includes("Nightly");
  scheduleNotice.revision += 1;
  await settle();
  scheduleNotice.revision += 1;
  await settle();
  answers[1].resolve(listed({ schedules: [nightly()] }));
  await settle();
  answers[0].resolve(listed());
  await settle();
  expect(shown()).toBe(true);

  scheduleNotice.revision += 1;
  await settle();
  inventory.workspace = null;
  await settle();
  answers[2].resolve(listed({ schedules: [nightly()] }));
  await settle();
  expect(shown()).toBe(false);
});
