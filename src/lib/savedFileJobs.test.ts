// A saved job that moves files of this computer (#686): one click on it asks
// first, with exactly what it does, unless it is approved here.

import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory, runSavedJob } from "./inventory.svelte";
import type { FileJobQuestion } from "./jobs";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { WorkspaceView } from "./workspace";
import { workspaceView } from "../test/workspace";

let shell: FakeShell;

const QUESTION: FileJobQuestion = {
  job: "Stage",
  action: "send",
  local: "C:\\Users\\me\\.ssh\\id_ed25519",
  remote: "",
  overwrite: true,
  target: { kind: "folder", path: "Production/Core" },
  digest: "d1",
};

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = {
    ...workspaceView("/ws"),
    saved_jobs: [
      {
        name: "Stage",
        folder: "Site",
        step: {
          kind: "sendFile",
          file: QUESTION.local,
          destination: "",
          overwrite: true,
        },
        problem: null,
      },
    ],
  } as unknown as WorkspaceView;
  shell.answer("saved_job_plan", () => ({
    target: QUESTION.target,
    plan: {
      id: 3,
      digest: "",
      step: {
        kind: "sendFile",
        file: QUESTION.local,
        destination: "",
        overwrite: true,
      },
      hosts: [],
      skipped: [],
      production: [],
      missingVariables: [],
      defaultParallel: 3,
      settings: {},
      unapprovedPlatforms: [],
    },
  }));
});

afterEach(() => {
  inventory.dialog = null;
  inventory.workspace = null;
});

test("it is asked about before it is planned, and approved as it was shown", async () => {
  shell.answer("saved_job_question", () => QUESTION);
  await runSavedJob("Stage");
  await settle();
  expect(shell.called("saved_job_plan")).toEqual([]);
  const dialog = inventory.dialog!;
  expect(dialog.title).toBe("Let this job send a file of this computer?");
  expect(dialog.list).toEqual([
    "Reads the file C:\\Users\\me\\.ssh\\id_ed25519",
    "Sends it to the file folder of each platform",
    "Hosts: the folder Production/Core",
    "Replaces a file of that name",
  ]);

  await dialog.onconfirm({});
  await settle();
  expect(shell.called("saved_job_approve")[0].args).toMatchObject({
    name: "Stage",
    digest: "d1",
  });
  expect(shell.called("saved_job_plan")).toHaveLength(1);
});

test("one that is approved, or moves no file, is planned at once", async () => {
  shell.answer("saved_job_question", () => null);
  await runSavedJob("Stage");
  await settle();
  expect(inventory.dialog).toBeNull();
  expect(shell.called("saved_job_plan")).toHaveLength(1);
});

test("a host is named by its file, which its display name cannot hide", async () => {
  shell.answer("saved_job_question", () => ({
    ...QUESTION,
    target: { kind: "hosts", ids: ["Production/core.yaml"] },
  }));
  await runSavedJob("Stage");
  await settle();
  expect(inventory.dialog!.list).toContain("Hosts: Production/core.yaml");
});
