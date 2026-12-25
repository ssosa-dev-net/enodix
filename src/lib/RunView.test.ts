// A kept run's tab (#69): a run a schedule started, and one that did not
// run at all, say so (#329).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import RunView from "./RunView.svelte";
import { apply, liveJobs, type LiveJob } from "./jobs.svelte";
import { jobDrafts } from "./jobTabs.svelte";
import type { RunList, StoredRun } from "./jobs";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt, workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
  liveJobs.jobs = [];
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
    mark: "1",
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

test("a run names the saved job it was started from (#602)", async () => {
  await show(kept({ saved_job: "Nightly check" }));
  expect(document.querySelector("[data-run-saved-job]")?.textContent).toContain(
    "A run of the saved job “Nightly check”.",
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
  expect(document.querySelector("[data-run-saved-job]")).toBeNull();
  expect(document.querySelector("[data-run-not-run]")).toBeNull();
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "1 done",
  );
});

test("a run says which hosts' logins a coming release refuses (#497)", async () => {
  const host = (name: string, login_warnings?: string[]) =>
    ({
      id: `Site/${name}.yaml`,
      name,
      address: "192.0.2.1",
      state: { kind: "done" },
      file: `output/Site/${name}.txt`,
      login_warnings,
    }) as StoredRun["hosts"][number];
  const bastion = "the jump host b did not say that it accepts SHA-2";
  const device = "this device did not say that it accepts SHA-2";
  await show(
    kept({
      hosts: [host("r1", [bastion]), host("r2"), host("r3", [bastion, device])],
    }),
  );
  const said = [...document.querySelectorAll("[data-login-warning]")].map(
    (line) => line.textContent?.replace(/\s+/g, " ").trim(),
  );
  expect(said).toEqual([`r1, r3: ${bastion}.`, `r3: ${device}.`]);
  // They count as done all the same.
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "3 done",
  );
});

test("a run that held hosts after a refused password says why, and goes on anyway (#488)", async () => {
  const host = (name: string, state: unknown) =>
    ({
      id: `Site/${name}.yaml`,
      name,
      address: "192.0.2.1",
      state,
      file: `output/Site/${name}.txt`,
    }) as StoredRun["hosts"][number];
  const reason = "r1 refused the password";
  shell.answer("job_run_again", () => ({
    target: { kind: "hosts", ids: ["Site/r2.yaml"] },
    plan: { id: 9, step: { kind: "configBackup" }, hosts: [], skipped: [] },
  }));
  await show(
    kept({
      hosts: [
        host("r1", { kind: "failed", reason: "the device refused the login" }),
        host("r2", { kind: "notTried", reason }),
      ],
    }),
  );
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "0 done, 1 failed, 1 not tried",
  );
  const row = document.querySelector('[data-run-host="Site/r2.yaml"]');
  expect(row?.textContent).toContain("Not tried");
  expect(row?.querySelector("[data-run-reason]")?.textContent).toBe(reason);
  expect(document.querySelector("[data-run-not-tried]")?.textContent).toContain(
    "1 host was not tried",
  );

  document
    .querySelector<HTMLButtonElement>("[data-run-action=anyway]")!
    .click();
  await settle();
  expect(shell.called("job_run_again")[0]?.args).toEqual({
    workspace: "/ws",
    run: "2026-12-20_02-00-00",
    notTried: true,
  });
  const draft = Object.values(jobDrafts).find(
    (draft) => draft.planned?.id === 9,
  );
  expect(draft?.goOnAnyway).toBe(true);
  // The tab belongs to the run's workspace (#518).
  expect(draft?.workspace).toBe("/ws");
});

test("a run still going names the host that another's login waits for (#622)", async () => {
  const host = (name: string) =>
    ({
      id: `Site/${name}.yaml`,
      name,
      address: "192.0.2.1",
      state: { kind: "connecting" },
      file: `output/Site/${name}.txt`,
    }) as StoredRun["hosts"][number];
  const run = kept({ ended: null, hosts: [host("r1"), host("r2")] });
  const what = "r1 to accept the same password";
  liveJobs.jobs = [
    {
      id: 1,
      workspace: rootAt("/ws"),
      run: run.id,
      label: "Site",
      target: run.target,
      plan: {} as LiveJob["plan"],
      states: {},
      waits: { "Site/r2.yaml": what },
      outputs: {},
      backups: {},
      gitStore: null,
      exits: {},
      progress: {},
      bytes: {},
      fetched: {},
      loginWarnings: {},
      file: null,
      finished: false,
      events: 0,
    },
  ];
  await show(run);
  const waits = (name: string) =>
    document.querySelector(
      `[data-run-host="Site/${name}.yaml"] [data-run-waits]`,
    );
  expect(waits("r1")).toBeNull();
  expect(waits("r2")?.textContent).toBe(`waits for ${what}`);

  apply(liveJobs.jobs[0], {
    kind: "waitsFor",
    host: "Site/r2.yaml",
    what: null,
  });
  await settle();
  expect(waits("r2")).toBeNull();
});

test("a backup run says what the git store did with it (#532)", async () => {
  await show(
    kept({ git_store: { kind: "failed", reason: "not a repository" } }),
  );
  const said = document.querySelector("[data-run-git-store]");
  expect(said?.getAttribute("data-run-git-store")).toBe("failed");
  expect(said?.textContent).toContain(
    "The git store was not updated: not a repository",
  );
});

test("the run of a saved job that is gone names it and cannot be run again (#532)", async () => {
  await show(
    kept({
      schedule: "Nightly",
      step: { kind: "goneJob", name: "Greet" },
      target: { kind: "hosts", ids: [] },
      not_run: 'the workspace has no saved job "Greet" now',
    }),
  );
  expect(document.querySelector("h2")?.textContent).toBe("Saved job Greet");
  expect(document.querySelector("header .meta")?.textContent).toContain(
    "its own hosts",
  );
  expect(document.querySelector("[data-run-action=again]")).toBeNull();
  expect(document.querySelector("[data-save-job]")).toBeNull();
  expect(document.querySelector("[data-run-action=delete]")).not.toBeNull();
});
