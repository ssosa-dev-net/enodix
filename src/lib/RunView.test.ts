// A kept run's tab (#69): a run a schedule started, and one that did not
// run at all, say so (#329).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import RunView from "./RunView.svelte";
import { apply, liveJobs, type LiveJob } from "./jobs.svelte";
import { jobDrafts } from "./jobTabs.svelte";
import type { RunList, StoredRun } from "./jobs";
import { reactiveProps } from "../test/reactive.svelte";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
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

test("a file job that did not run is not saved from its run, which would approve it (#686)", async () => {
  const step = {
    kind: "sendFile",
    file: "C:\\keys\\id\u202E.txt",
    destination: "",
    overwrite: false,
  } as const;
  const saves = () => document.querySelector("[data-save-job=open]");
  const not_run = `the job sends ${step.file} from this computer`;
  await show(kept({ step, saved_job: "Pulled", not_run }));
  expect(saves()).toBeNull();
  expect(document.body.textContent).not.toContain("\u202E");
  expect(document.querySelector("[data-run-file-name]")?.textContent).toContain(
    "id\\u{202E}.txt",
  );
  unmount(component!);
  await show(kept({ step, saved_job: "Pulled" }));
  expect(saves()).not.toBeNull();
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
      neighbours: {},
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

// Kept output can be large, or on a slow disk (#494).
test("a host's output is shown under that host only, however long it is read", async () => {
  const host = (id: string) =>
    ({
      id: `${id}.yaml`,
      name: id,
      address: "192.0.2.1",
      state: { kind: "done" },
      file: `output/${id}.txt`,
    }) as StoredRun["hosts"][number];
  const reads = new Map<string, Pending<string>>();
  shell.answer("job_run_output", ({ output }) => {
    const read = pending<string>();
    reads.set((output as { host: string }).host, read);
    return read.promise;
  });
  await show(kept({ hosts: [host("r1"), host("r2"), host("r3")] }));
  const output = () => document.querySelector("[data-run-output]")!;
  const choose = async (id: string) => {
    document
      .querySelector<HTMLButtonElement>(`[data-run-host="${id}.yaml"]`)!
      .click();
    await settle();
  };
  const answer = async (id: string, how: (read: Pending<string>) => void) => {
    how(reads.get(`${id}.yaml`)!);
    await settle();
  };
  expect(output().textContent).toBe("Reading the output…");
  await answer("r1", (read) => read.resolve("hostname r1\n"));
  expect(output().textContent).toBe("hostname r1\n");

  await choose("r2");
  expect(output().getAttribute("data-run-output")).toBe("r2.yaml");
  expect(output().textContent).toBe("Reading the output…");
  // It is left again: neither its output nor why it has none is shown.
  await choose("r3");
  await answer("r2", (read) => read.reject("r2 cannot be read"));
  expect(output().textContent).toBe("Reading the output…");
  expect(document.body.textContent).not.toContain("r2 cannot be read");

  await answer("r3", (read) => read.reject("r3 cannot be read"));
  expect(output().textContent).toBe("");
  expect(document.body.textContent).toContain("r3 cannot be read");
});

test("what was found in one run is not shown once another is", async () => {
  const run = (id: string) =>
    kept({
      id,
      hosts: [
        {
          id: "r1.yaml",
          name: "r1",
          address: "192.0.2.1",
          state: { kind: "done" },
          file: "output/r1.txt",
        } as StoredRun["hosts"][number],
      ],
    });
  const runs = [run("2026-12-20_02-00-00"), run("2026-12-21_02-00-00")];
  shell.answer("job_runs", (): RunList => ({
    runs,
    damaged: [],
    running: [],
    mark: "1",
  }));
  shell.answer("job_run_output", () => "hostname r1\n");
  const found = pending<unknown>();
  shell.answer("job_run_search", () => found.promise);
  const props = reactiveProps({ run: runs[0].id, onclose: () => {} });
  component = mount(RunView, { target: document.body, props });
  await settle();
  const box = document.querySelector<HTMLInputElement>("[name=run-search]")!;
  box.value = "hostname";
  box.dispatchEvent(new Event("input", { bubbles: true }));
  document
    .querySelector<HTMLFormElement>("[data-run-search]")!
    .dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  await settle();
  expect(shell.called("job_run_search")[0]?.args.run).toBe(runs[0].id);

  props.run = runs[1].id;
  await settle();
  found.resolve([
    {
      host: "r1.yaml",
      name: "r1",
      count: 1,
      lines: [{ number: 1, text: "hostname r1" }],
    },
  ]);
  await settle();
  expect(document.querySelector("[data-search-hits]")).toBeNull();
  // And the next search goes.
  expect(
    document.querySelector<HTMLButtonElement>("[data-run-action=search]")!
      .disabled,
  ).toBe(false);
});

test("a snippet's run shows its table and a host's text again (#712)", async () => {
  shell.answer("job_run_table", () => ({
    commands: [{ name: "show clock", hosts: 1 }],
    untabled: [],
    table: {
      name: "show clock",
      columns: ["time"],
      rows: [{ host: "r1.yaml", name: "r1", cells: ["10:00"] }],
      more: 0,
      emptyColumns: [],
      without: [],
    },
    unread: [],
    problems: [],
  }));
  shell.answer("job_run_output", () => "r1#show clock");
  const button = () =>
    document.querySelector<HTMLElement>("[data-run-action=table]");
  await show(kept({}));
  expect(button()).toBeNull();
  unmount(component!);

  const host = { id: "r1.yaml", name: "r1", address: "192.0.2.1" };
  await show(
    kept({
      id: "2026-12-20_03-00-00",
      step: { kind: "snippet", name: "Clock" } as StoredRun["step"],
      hosts: [
        { ...host, state: { kind: "done" }, file: "output/r1.txt" },
      ] as StoredRun["hosts"],
    }),
  );
  button()!.click();
  await settle();
  flushSync();
  expect(document.querySelector("[data-run-host]")).toBeNull();
  document.querySelector<HTMLElement>("[data-table-row] button")!.click();
  await settle();
  flushSync();
  expect(document.querySelector("[data-run-table]")).toBeNull();
  expect(
    document
      .querySelector("[data-run-output]")
      ?.getAttribute("data-run-output"),
  ).toBe("r1.yaml");
});

test("a host compared with itself is not offered: the other output is chosen again", async () => {
  const host = (name: string) =>
    ({
      id: `${name}.yaml`,
      name,
      address: "192.0.2.1",
      state: { kind: "done" },
      file: `output/${name}.txt`,
    }) as StoredRun["hosts"][number];
  await show(kept({ hosts: [host("r1"), host("r2")] }));
  shell.answer("job_compare", () => [{ kind: "same", old: 1, text: "x" }]);
  const choose = async (name: string, value: string) => {
    const select = document.querySelector<HTMLSelectElement>(`[name=${name}]`)!;
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
  };
  const compare = () =>
    document.querySelector<HTMLButtonElement>("[data-run-action=compare]")!;
  await choose("compare-new", `${kept().id}|r2.yaml`);
  compare().click();
  await settle();
  expect(document.querySelector("[data-diff]")).not.toBeNull();
  await choose("compare-old", "r2.yaml");
  expect(compare().disabled).toBe(true);
  // What it shows was of the other pair.
  expect(document.querySelector("[data-diff]")).toBeNull();
});
