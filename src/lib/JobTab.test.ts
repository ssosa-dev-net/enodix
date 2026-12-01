// Pre-flight stops a job whose hosts a workspace definition not approved on
// this computer drives (#89, second review of #196): Start is not
// available until the definition is approved here, the same for a command
// job and a file job into the definition's file folder.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import JobTab from "./JobTab.svelte";
import { addDraft, type JobKind } from "./jobTabs.svelte";
import type { JobStep, ShownPlan } from "./jobs";
import type { PlatformInUse } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

const MINE: PlatformInUse = {
  definition: {
    name: "mine",
    otherNames: [],
    prompt: "#",
    disablePaging: "terminal length 0",
    privilegeCommand: null,
    privilegePrompt: null,
    showConfig: null,
    ignoredLines: null,
    fileFolder: "/stage",
  },
  source: "workspace",
  digest: "ab".repeat(32),
};

const SNIPPET: JobStep = { kind: "snippet", name: "Show", answers: {} };
const SEND: JobStep = {
  kind: "sendFile",
  file: "C:/images/image.bin",
  destination: "",
  overwrite: false,
};

/** A plan of one host driven by `mine`, approved or not. */
function planned(id: number, step: JobStep, approved: boolean): ShownPlan {
  return {
    id,
    step,
    hosts: [
      {
        id: "r1.yaml",
        name: "r1",
        address: "192.0.2.1",
        environment: null,
        platform: "mine",
        destination: step.kind === "sendFile" ? "/stage/image.bin" : undefined,
        platformInUse: MINE,
        platformWarning: approved
          ? undefined
          : "its platform definition mine comes from the workspace and is not approved on this computer",
      },
    ],
    skipped: [],
    production: [],
    missingVariables: [],
    file: step.kind === "sendFile" ? { name: "image.bin", size: 5 } : undefined,
    defaultParallel: step.kind === "sendFile" ? 3 : 10,
    unapprovedPlatforms: approved ? [] : [MINE],
  } as ShownPlan;
}

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

const start = () =>
  document.querySelector<HTMLButtonElement>("[data-job=start]")!;

for (const [kind, step] of [
  ["snippet", SNIPPET],
  ["file", SEND],
] as [JobKind, JobStep][]) {
  test(`${kind} job: Start waits for the definition's approval, which plans again`, async () => {
    shell.answer("job_plan", () => planned(2, step, true));
    shell.answer("platform_approve", () => null);
    const subject = addDraft({
      kind,
      target: { kind: "folder", path: "" },
      label: "lab",
      planned: planned(1, step, false),
    });
    component = mount(JobTab, {
      target: document.body.appendChild(document.createElement("div")),
      props: { subject, onclose: () => {} },
    });
    await settle();

    const box = document.querySelector("[data-job-unapproved-platform=mine]");
    expect(box).not.toBe(null);
    expect(box?.textContent).toContain("cannot start until you");
    // What it says the definition is used for: a file job sends no command
    // (second re-review of #196).
    if (kind === "file") {
      expect(box?.textContent).toContain("sends the file into its file folder");
      expect(
        box?.querySelector("[data-job-unapproved-folder]")?.textContent,
      ).toBe("/stage");
      expect(box?.textContent).not.toContain("enable secret");
    } else {
      expect(box?.textContent).toContain("sends its commands");
      expect(box?.querySelector("[data-job-unapproved-folder]")).toBe(null);
    }
    expect(document.querySelector("[data-job-platform-warning]")).not.toBe(
      null,
    );
    expect(start().disabled).toBe(true);
    start().click();
    await settle();
    expect(shell.called("job_start")).toEqual([]);

    document
      .querySelector<HTMLButtonElement>("[data-platform-approve=mine]")!
      .click();
    await settle();
    expect(shell.called("platform_approve").map((call) => call.args)).toEqual([
      { name: "mine", digest: MINE.digest },
    ]);
    expect(shell.called("job_plan")).toHaveLength(1);
    expect(document.querySelector("[data-job-unapproved-platform]")).toBe(null);
    expect(document.querySelector("[data-job-platform-warning]")).toBe(null);
    expect(start().disabled).toBe(false);
  });
}

test("the approve box writes out invisible characters of the definition's name (#228)", async () => {
  const name = "mine\u202Egnp";
  const plan = planned(1, SNIPPET, false);
  const definition = { ...MINE.definition, name };
  plan.unapprovedPlatforms = [{ ...MINE, definition }];
  const subject = addDraft({
    kind: "snippet",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: plan,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();

  const box = document.querySelector("[data-job-unapproved-platform]");
  expect(box?.querySelector("strong")?.textContent).toBe(
    String.raw`mine\u{202E}gnp`,
  );
  expect(box?.textContent).not.toContain("\u202E");
});
