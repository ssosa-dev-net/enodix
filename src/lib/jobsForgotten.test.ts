// A finished job that the shell forgets by itself, such as an automatic
// refresh of the neighbour list (#684): it goes from every window. In a file
// of its own, as a page follows the jobs once.

import { expect, test } from "vitest";
import { liveJobs, startLiveJobs, type LiveJob } from "./jobs.svelte";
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

test("a finished job that the shell forgets goes here too, and stays gone", async () => {
  const shell = fakeShell();
  shell.answer("jobs_live", () => []);
  await startLiveJobs();
  await shell.emit("job-started", { ...job(), id: 7, run: "auto" });
  await shell.emit("job-started", { ...job(), id: 8, run: "mine" });
  const runs = () => liveJobs.jobs.map((entry) => entry.run);
  expect(runs()).toEqual(["auto", "mine"]);
  const before = liveJobs.revision;
  await shell.emit("job-forgotten", 7);
  expect(runs()).toEqual(["mine"]);
  expect(liveJobs.revision).toBe(before + 1);
  // A record read before that and answered late does not bring it back: the
  // gap in job 8's events has the records read again.
  shell.answer("jobs_live", () => [
    { ...job(), id: 7, run: "auto" },
    { ...job(), id: 8, run: "mine", events: 5 },
  ]);
  await shell.emit("job-event", {
    id: 8,
    number: 5,
    event: { kind: "output", host: "r1.yaml", text: "" },
  });
  await expect.poll(() => liveJobs.jobs[0].events).toBe(5);
  expect(runs()).toEqual(["mine"]);
});
