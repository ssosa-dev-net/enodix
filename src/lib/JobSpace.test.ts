// "Check the free space of every device first" of a file job's pre-flight
// (#686): Start asks every device before anything is sent, goes on by itself
// where the file fits everywhere, and otherwise leaves the choice to the
// user.

import type { Channel } from "@tauri-apps/api/core";
import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import JobTab from "./JobTab.svelte";
import { addDraft } from "./jobTabs.svelte";
import type { HostSpace, ShownPlan, SpaceEvent } from "./jobs";
import { inventory } from "./inventory.svelte";
import { policy, type PolicyView } from "./policy.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt, workspaceView } from "../test/workspace";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let events: Channel<SpaceEvent>;

function plan(production: string[] = []): ShownPlan {
  return {
    id: 7,
    digest: "digest-7",
    step: {
      kind: "sendFile",
      file: "C:/images/image.bin",
      destination: "",
      overwrite: true,
    },
    hosts: ["r1", "r2"].map((name) => ({
      id: `${name}.yaml`,
      name,
      address: "192.0.2.1",
      environment: production.length > 0 ? "production" : null,
      platform: "ios",
      destination: "flash:image.bin",
      spaceReading: { kind: "command", command: "dir flash:" },
    })),
    skipped: [],
    production,
    missingVariables: [],
    file: { name: "image.bin", size: 2048 },
    defaultParallel: 3,
    settings: {},
    unapprovedPlatforms: [],
  } as unknown as ShownPlan;
}

async function show(shown = plan()) {
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "file",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: shown,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();
}

const button = (name: string) =>
  document.querySelector<HTMLButtonElement>(`[data-job=${name}]`);
const told = () => document.querySelector("[data-job-space]");

async function says(spaces: Record<string, HostSpace>) {
  for (const [host, space] of Object.entries(spaces)) {
    events.onmessage({ kind: "host", host, space });
  }
  events.onmessage({ kind: "finished" });
  await settle();
}

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("jobs_live", () => []);
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  shell.answer("job_space_check", (args) => {
    events = args.onEvent as Channel<SpaceEvent>;
    return 4;
  });
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
  policy.view = null;
  document.body.innerHTML = "";
});

test("Start asks every device first and goes on by itself where the file fits", async () => {
  await show();
  expect(
    document.querySelector('[data-job-host="r1.yaml"]')?.textContent,
  ).toContain("Free space asked over SFTP, or with dir flash:");
  button("start")!.click();
  await settle();
  expect(shell.called("job_space_check")[0].args).toMatchObject({
    plan: 7,
    previewed: "digest-7",
    parallel: 3,
    confirmedProduction: [],
  });
  expect(shell.called("job_start")).toEqual([]);
  events.onmessage({
    kind: "host",
    host: "r1.yaml",
    space: { kind: "enough", free: 4096 },
  });
  await settle();
  expect(told()?.textContent).toContain("1 of 2");
  expect(shell.called("job_start")).toEqual([]);

  await says({ "r2.yaml": { kind: "alreadyThere" } });
  expect(shell.called("job_start")[0].args).toMatchObject({
    plan: 7,
    ignoreSpace: false,
  });
});

test("a device without room waits for the user, who leaves it out", async () => {
  await show();
  button("start")!.click();
  await settle();
  await says({
    "r1.yaml": { kind: "short", free: 1024, needed: 2048 },
    "r2.yaml": { kind: "enough", free: 4096 },
  });
  expect(shell.called("job_start")).toEqual([]);
  expect(told()?.textContent).toContain("does not fit on 1 device");
  expect(
    document.querySelector('[data-job-space-host="r1.yaml"]')?.textContent,
  ).toContain("1.0 KiB free, 2.0 KiB needed");
  expect(document.querySelector('[data-job-space-host="r2.yaml"]')).toBeNull();
  const start = button("start")!;
  expect(start.textContent?.replace(/\s+/g, " ")).toContain(
    "1 host, not to the 1 without room",
  );
  start.click();
  await settle();
  // The core leaves out the device that is short.
  expect(shell.called("job_start")[0].args).toMatchObject({
    ignoreSpace: false,
  });
});

test("or sends to all of them anyway", async () => {
  await show();
  button("start")!.click();
  await settle();
  const short: HostSpace = { kind: "short", free: 1024, needed: 2048 };
  await says({ "r1.yaml": short, "r2.yaml": short });
  expect(button("start")!.disabled).toBe(true);
  button("start-all")!.click();
  await settle();
  expect(shell.called("job_start")[0].args).toMatchObject({
    ignoreSpace: true,
  });
});

test("a device that cannot say is never taken for one with room", async () => {
  await show();
  button("start")!.click();
  await settle();
  await says({
    "r1.yaml": { kind: "unknown", reason: "it has no command" },
    "r2.yaml": { kind: "enough", free: 4096 },
  });
  expect(shell.called("job_start")).toEqual([]);
  expect(told()?.textContent).toContain(
    "1 device did not say how much room there is",
  );
  expect(
    document.querySelector('[data-job-space-host="r1.yaml"]')?.textContent,
  ).toContain("it has no command");
  expect(button("start-all")).toBeNull();
  button("check-space")!.click();
  await settle();
  expect(shell.called("job_space_check")).toHaveLength(2);
});

test("a check that is stopped sends nothing, whatever it still says", async () => {
  await show();
  button("start")!.click();
  await settle();
  button("stop-space-check")!.click();
  await settle();
  expect(shell.called("job_space_cancel")[0].args).toEqual({ check: 4 });
  expect(told()).toBeNull();
  const enough: HostSpace = { kind: "enough", free: 4096 };
  await says({ "r1.yaml": enough, "r2.yaml": enough });
  expect(shell.called("job_start")).toEqual([]);
  expect(button("start")!.disabled).toBe(false);
});

test("production is confirmed before the devices are asked", async () => {
  await show(plan(["r1.yaml", "r2.yaml"]));
  expect(button("start")!.disabled).toBe(true);
  document
    .querySelector<HTMLInputElement>("[name=job-confirm-production]")!
    .click();
  await settle();
  button("start")!.click();
  await settle();
  expect(shell.called("job_space_check")[0].args).toMatchObject({
    confirmedProduction: ["r1.yaml", "r2.yaml"],
  });
});

test("switched off, or where every job must be recorded, Start starts", async () => {
  await show();
  document.querySelector<HTMLInputElement>("[name=job-space-first]")!.click();
  await settle();
  button("start")!.click();
  await settle();
  expect(shell.called("job_space_check")).toEqual([]);
  expect(shell.called("job_start")).toHaveLength(1);

  await unmount(component!);
  document.body.innerHTML = "";
  policy.view = {
    report: { settings: [{ setting: "session_logs", rule: "required" }] },
    preferences: [],
    settings: [],
  } as unknown as PolicyView;
  await show();
  expect(document.querySelector("[data-job-space-first]")).toBeNull();
  button("start")!.click();
  await settle();
  expect(shell.called("job_space_check")).toEqual([]);
  expect(shell.called("job_start")).toHaveLength(2);
});

test("a config backup, which plans as its tab opens, shows its pre-flight", async () => {
  const backup = { ...plan(), step: { kind: "configBackup" } };
  shell.answer("job_plan", () => backup);
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "backup",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: null,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();
  expect(document.querySelector('[data-job-host="r1.yaml"]')).not.toBeNull();
  expect(document.querySelector("[data-job-space-first]")).toBeNull();
});
