// A running job's events as the Jobs tab keeps them: a backup's word on
// its host's retention (#357) and what a host's login waits for (#622) are
// kept per host, live only.

import { expect, test } from "vitest";
import { apply, liveJobs, startLiveJobs, type LiveJob } from "./jobs.svelte";
import { fakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

function job(): LiveJob {
  return {
    id: 1,
    workspace: rootAt(""),
    run: "r",
    label: "Site",
    target: { kind: "folder", path: "Site" },
    plan: {} as LiveJob["plan"],
    states: {},
    waits: {},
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
  };
}

test("a backup's retention note is kept for its host", () => {
  const live = job();
  apply(live, {
    kind: "backup",
    host: "Site/r1.yaml",
    outcome: { kind: "saved", version: "v1" },
    retention: "The workspace asks to keep only 1 version: not approved",
  });
  apply(live, {
    kind: "backup",
    host: "Site/r2.yaml",
    outcome: { kind: "saved", version: "v1" },
  });
  expect(live.backups["Site/r1.yaml"]).toEqual({
    kind: "saved",
    version: "v1",
  });
  expect(live.retention).toEqual({
    "Site/r1.yaml": "The workspace asks to keep only 1 version: not approved",
  });
});

test("a login that worked with a warning is kept for its host (#497)", () => {
  const live = job();
  const host = (id: string) => ({
    id,
    name: id,
    state: { kind: "done" as const },
    output: "",
    backup: null,
    exit_status: null,
    bytes: null,
  });
  apply(live, {
    kind: "finished",
    hosts: [{ ...host("r1.yaml"), login_warnings: ["SHA-1"] }, host("r2.yaml")],
  });
  expect(live.states["r1.yaml"]).toEqual({ kind: "done" });
  expect(live.loginWarnings).toEqual({ "r1.yaml": ["SHA-1"] });
});

test("what a host waits for goes once it is over, or the host goes on", () => {
  const live = job();
  const what = "r1 to accept the same password";
  for (const host of ["Site/r2.yaml", "Site/r3.yaml", "Site/r4.yaml"]) {
    apply(live, { kind: "waitsFor", host, what });
  }
  expect(live.waits["Site/r2.yaml"]).toBe(what);
  apply(live, { kind: "waitsFor", host: "Site/r2.yaml", what: null });
  apply(live, {
    kind: "state",
    host: "Site/r3.yaml",
    state: { kind: "running" },
  });
  expect(live.waits).toEqual({ "Site/r4.yaml": what });
  apply(live, { kind: "finished", hosts: [] });
  expect(live.waits).toEqual({});
});

test("the lists of runs are read again once runs were deleted by age", async () => {
  const shell = fakeShell();
  shell.answer("jobs_live", () => []);
  await startLiveJobs();
  const before = liveJobs.revision;
  await shell.emit("runs-deleted", 3);
  expect(liveJobs.revision).toBe(before + 1);
});

test("a running host's long output keeps its last lines, and all of it at the end", () => {
  const live = job();
  const host = "Site/r1.yaml";
  const chunk = "0123456789abcde\n".repeat(4096);
  let sent = "";
  for (let n = 0; n < 40; n += 1) {
    const text = `part ${n}\n${chunk}`;
    sent += text;
    apply(live, { kind: "output", host, text });
  }
  expect(live.outputs[host].length).toBeLessThan(sent.length / 2);
  expect(live.outputs[host]).toMatch(/^\(The start is left out/);
  expect(live.outputs[host].endsWith(`part 39\n${chunk}`)).toBe(true);
  apply(live, {
    kind: "finished",
    hosts: [
      {
        id: host,
        name: "r1",
        state: { kind: "done" },
        output: sent,
        backup: null,
        exit_status: null,
        bytes: null,
      },
    ],
  });
  expect(live.outputs[host]).toBe(sent);
});
