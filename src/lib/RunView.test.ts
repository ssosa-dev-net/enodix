// A kept run's tab (#69): a run a schedule started, and one that did not
// run at all, say so (#329).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import RunView from "./RunView.svelte";
import { jobDrafts } from "./jobTabs.svelte";
import type { RunList, StoredRun } from "./jobs";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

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
