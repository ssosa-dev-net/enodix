// Pre-flight stops a job whose hosts a workspace definition not approved on
// this computer drives (#89, second review of #196): Start is not
// available until the definition is approved here, the same for a command
// job and a file job into the definition's file folder.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import JobTab from "./JobTab.svelte";
import { approvalChanges } from "./approvals.svelte";
import { addDraft, jobDrafts, type JobKind } from "./jobTabs.svelte";
import { apply, liveJobs } from "./jobs.svelte";
import { stateText, type JobStep, type ShownPlan } from "./jobs";
import type { PlatformInUse, WorkspaceView } from "./workspace";
import { inventory } from "./inventory.svelte";
import { unsavedForms } from "./leftBehind.svelte";
import { policy, type PolicyView } from "./policy.svelte";
import { python, type PythonView } from "./python.svelte";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
import { rootAt, workspaceView } from "../test/workspace";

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
    errorPatterns: null,
    pagerPattern: null,
    quietTimeout: null,
    commandTimeout: null,
    checksumCommand: null,
    checksumAlgorithm: null,
    fileFolder: "/stage",
    guardedCommands: null,
  },
  source: "workspace",
  digest: "ab".repeat(32),
};

const SNIPPET: JobStep = {
  kind: "snippet",
  name: "Show",
  answers: {},
  carryOn: false,
};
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
    digest: "",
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
    settings: {},
    unapprovedPlatforms: approved ? [] : [MINE],
  } as ShownPlan;
}

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
});

afterEach(() => {
  inventory.workspace = null;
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
      workspace: rootAt("/ws"),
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

    const changes = approvalChanges.count;
    document
      .querySelector<HTMLButtonElement>("[data-platform-approve=mine]")!
      .click();
    await settle();
    expect(shell.called("platform_approve").map((call) => call.args)).toEqual([
      { workspace: "/ws", name: "mine", digest: MINE.digest },
    ]);
    // The list of approvals in Preferences reads it (#211).
    expect(approvalChanges.count).toBe(changes + 1);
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
    workspace: rootAt("/ws"),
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

test("pre-flight says which error rule applies to each snippet host (#156)", async () => {
  const plan = planned(1, SNIPPET, true);
  plan.hosts = [
    { ...plan.hosts[0], onError: { kind: "stop", patterns: "^% \u202E" } },
    {
      ...plan.hosts[0],
      id: "r2.yaml",
      name: "r2",
      onError: { kind: "carryOn" },
    },
    {
      ...plan.hosts[0],
      id: "r3.yaml",
      name: "r3",
      onError: { kind: "noPatterns" },
    },
  ];
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const text = (id: string) =>
    document.querySelector(`[data-job-host="${id}"]`)?.textContent ?? "";
  expect(text("r1.yaml")).toContain(
    String.raw`Stops at the first error line matching ^% \u{202E}`,
  );
  expect(text("r2.yaml")).toContain("Carries on after errors");
  expect(text("r3.yaml")).toContain("No error patterns");
});

test("pre-flight shows each host's times and where they come from, and sets the job's own (#157)", async () => {
  const plan = planned(1, SNIPPET, true);
  plan.hosts = [
    {
      ...plan.hosts[0],
      timeouts: {
        quiet: { seconds: 120, source: "platform" },
        longest: { seconds: 1800, source: "default" },
      },
    },
  ];
  shell.answer("job_plan", () => planned(2, SNIPPET, true));
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const row = document.querySelector('[data-job-host="r1.yaml"]');
  expect(row?.textContent).toContain("Quiet time 120 s (its platform's)");
  expect(row?.textContent).toContain("longest command 1800 s (the default)");

  const quiet = document.querySelector<HTMLInputElement>(
    '[name="job-quiet-timeout"]',
  )!;
  expect(quiet.placeholder).toBe("60");
  quiet.value = "300";
  quiet.dispatchEvent(new Event("input", { bubbles: true }));
  quiet.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  const calls = shell.called("job_plan");
  expect(calls[calls.length - 1].args).toMatchObject({
    settings: { quietTimeout: 300 },
  });

  quiet.value = "0";
  quiet.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  expect(quiet.getAttribute("aria-invalid")).toBe("true");
  expect(start().disabled).toBe(true);
});

test("a saved job planned again with other answers stays that job (#602)", async () => {
  shell.answer("job_plan", () => planned(2, SNIPPET, true));
  const asking = planned(1, SNIPPET, true);
  asking.missingVariables = ["vlan"];
  asking.savedJob = "Nightly check";
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "snippet",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: asking,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();
  document.querySelector("form")!.requestSubmit();
  await settle();
  expect(shell.called("job_plan")[0]?.args).toMatchObject({
    savedJob: "Nightly check",
  });
});

test("a job counts as not saved from the first change to its start", async () => {
  shell.answer("jobs_live", () => []);
  // The plan's own number of hosts at once is not the user's change.
  shell.answer("job_plan", () => ({
    ...planned(2, SNIPPET, true),
    defaultParallel: 7,
  }));
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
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
  const parallel = document.querySelector<HTMLInputElement>(
    '[name="job-parallel"]',
  )!;
  expect(parallel.value).toBe("7");
  expect(unsavedForms()).toEqual([]);

  parallel.value = "2";
  parallel.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  expect(unsavedForms()).toEqual([
    "what you entered for the job “Back up lab”",
  ]);

  start().click();
  await settle();
  expect(shell.called("job_start")).toHaveLength(1);
  expect(unsavedForms()).toEqual([]);
});

test("hosts at once set on a new job survive a replan and are saved (#157)", async () => {
  // The core reports a job's own hosts at once as the plan's default.
  shell.answer("job_plan", (args) => {
    const plan = planned(2, SNIPPET, true);
    const own = (args as { settings?: { parallel?: number } }).settings
      ?.parallel;
    return own === undefined ? plan : { ...plan, defaultParallel: own };
  });
  shell.answer("saved_job_secret_answers", () => []);
  shell.answer("saved_job_save", () => ({ value: null, workspace: null }));
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "snippet",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: planned(1, SNIPPET, true),
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();

  const parallel = document.querySelector<HTMLInputElement>(
    '[name="job-parallel"]',
  )!;
  parallel.value = "5";
  parallel.dispatchEvent(new Event("input", { bubbles: true }));
  parallel.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  const quiet = document.querySelector<HTMLInputElement>(
    '[name="job-quiet-timeout"]',
  )!;
  quiet.value = "300";
  quiet.dispatchEvent(new Event("input", { bubbles: true }));
  quiet.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  expect(parallel.value).toBe("5");

  document.querySelector<HTMLButtonElement>('[data-save-job="open"]')!.click();
  await settle();
  const name = document.querySelector<HTMLInputElement>(
    '[name="save-job-name"]',
  )!;
  name.value = "Five";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  document.querySelector<HTMLButtonElement>('[data-save-job="save"]')!.click();
  await settle();
  const saved = shell.called("saved_job_save");
  expect(saved[saved.length - 1].args).toMatchObject({
    job: { settings: { parallel: 5, quietTimeout: 300 } },
  });
});

test("a saved job whose hosts at once equal the default keeps them when saved again (#157)", async () => {
  const plan = planned(1, SNIPPET, true);
  plan.settings = { parallel: 10 };
  shell.answer("saved_job_secret_answers", () => []);
  shell.answer("saved_job_save", () => ({ value: null, workspace: null }));
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const parallel = document.querySelector<HTMLInputElement>(
    '[name="job-parallel"]',
  )!;
  expect(parallel.value).toBe("10");
  document.querySelector<HTMLButtonElement>('[data-save-job="open"]')!.click();
  await settle();
  const name = document.querySelector<HTMLInputElement>(
    '[name="save-job-name"]',
  )!;
  name.value = "Again";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  document.querySelector<HTMLButtonElement>('[data-save-job="save"]')!.click();
  await settle();
  const saved = shell.called("saved_job_save");
  expect(saved[saved.length - 1].args).toMatchObject({
    job: { settings: { parallel: 10 } },
  });
});

/** A plan of two snippet hosts whose lines are filled per host (#158). */
function withLines(): ShownPlan {
  const plan = planned(1, SNIPPET, true);
  plan.digest = "digest-1";
  const line = (kind: string, text: string) => ({ kind, text }) as never;
  plan.hosts = [
    {
      ...plan.hosts[0],
      lines: [
        line("privilege", "enable"),
        line("enableSecret", "(hidden)"),
        line("paging", "terminal length 0"),
        line("line", "no ip route 0.0.0.0 0.0.0.0 192.0.2.254"),
      ],
    },
    {
      ...plan.hosts[0],
      id: "r2.yaml",
      name: "r2",
      differs: true,
      lines: [line("line", "no ip route 0.0.0.0 0.0.0.0 192.0.2.99")],
    },
  ];
  return plan;
}

function mountPlan(plan: ShownPlan) {
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "snippet",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: plan,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
}

test("pre-flight shows what every host is sent only while it is the same, and says what else goes", async () => {
  mountPlan(withLines());
  await settle();
  expect(document.querySelector("[data-job-sends]")).toBe(null);
  unmount(component!);
  component = null;

  const plan = withLines();
  plan.hosts = [plan.hosts[0]];
  mountPlan(plan);
  await settle();
  const sends = document.querySelector("[data-job-sends]")!;
  expect(sends.querySelector("pre")?.textContent).toBe(
    "no ip route 0.0.0.0 0.0.0.0 192.0.2.254",
  );
  expect(sends.textContent).toContain("what gets a session ready");
});

test("a host's row opens the exact lines it will be sent and marks the host that differs (#158)", async () => {
  mountPlan(withLines());
  await settle();

  expect(document.querySelector("[data-job-lines='r1.yaml']")).toBe(null);
  expect(document.querySelector("[data-job-differs='r1.yaml']")).toBe(null);
  expect(document.querySelector("[data-job-differs='r2.yaml']")).not.toBe(null);

  document
    .querySelector<HTMLButtonElement>("[data-job-lines-toggle='r1.yaml']")!
    .click();
  await settle();
  const open = document.querySelector("[data-job-lines='r1.yaml']")!;
  expect(
    [...open.querySelectorAll("li code")].map((code) => code.textContent),
  ).toEqual([
    "enable",
    "(hidden)",
    "terminal length 0",
    "no ip route 0.0.0.0 0.0.0.0 192.0.2.254",
  ]);
  expect(
    [...open.querySelectorAll("li")].map((li) => li.dataset.jobLineKind),
  ).toEqual(["privilege", "enableSecret", "paging", "line"]);

  document
    .querySelector<HTMLButtonElement>("[data-job-lines-toggle='r1.yaml']")!
    .click();
  await settle();
  expect(document.querySelector("[data-job-lines='r1.yaml']")).toBe(null);
});

test("Copy all as text copies every host's lines, secrets hidden (#158)", async () => {
  const write = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: write },
    configurable: true,
  });
  mountPlan(withLines());
  await settle();

  document
    .querySelector<HTMLButtonElement>("[data-job-copy-all] button")!
    .click();
  await settle();
  expect(write).toHaveBeenCalledWith(
    [
      "# r1",
      "enable",
      "(hidden)",
      "terminal length 0",
      "no ip route 0.0.0.0 0.0.0.0 192.0.2.254",
      "",
      "# r2",
      "no ip route 0.0.0.0 0.0.0.0 192.0.2.99",
    ].join("\n"),
  );
});

test("Start passes back the digest the pre-flight showed (#158)", async () => {
  shell.answer("jobs_live", () => []);
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  mountPlan(withLines());
  await settle();

  start().click();
  await settle();
  expect(shell.called("job_start")[0]?.args).toMatchObject({
    plan: 1,
    previewed: "digest-1",
  });
});

test("a file job's pre-flight says which hosts are checked on the device and why not (#166)", async () => {
  const plan = planned(1, SEND, true);
  plan.hosts = [
    {
      ...plan.hosts[0],
      verification: {
        kind: "command",
        command: "verify /md5 flash:image.bin",
        algorithm: "MD5",
      },
    },
    {
      ...plan.hosts[0],
      id: "r2.yaml",
      name: "r2",
      verification: { kind: "off" },
    },
    {
      ...plan.hosts[0],
      id: "r3.yaml",
      name: "r3",
      verification: {
        kind: "unavailable",
        reason: "the platform frr has no checksum command",
      },
    },
  ];
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "file",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: plan,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();

  const cell = (id: string) =>
    document.querySelector(`[data-job-host="${id}"] [data-job-verification]`);
  expect(cell("r1.yaml")?.getAttribute("data-job-verification")).toBe(
    "command",
  );
  expect(cell("r1.yaml")?.textContent).toContain(
    "Checked on the device with verify /md5 flash:image.bin (MD5)",
  );
  expect(cell("r2.yaml")?.textContent).toContain("not checked (switched off)");
  expect(cell("r3.yaml")?.textContent).toContain(
    "not checked: the platform frr has no checksum command",
  );
});

/** A plan whose two hosts are sent `reload` (#120). */
function withReload(): ShownPlan {
  const plan = withLines();
  const line = (kind: string, text: string) => ({ kind, text }) as never;
  const hit = {
    number: 2,
    line: "reload",
    command: "rel[oad]",
    source: "everywhere" as const,
  };
  plan.hosts = plan.hosts.map((host) => ({
    ...host,
    lines: [line("paging", "terminal length 0"), line("line", "reload")],
    guarded: [hit],
  }));
  return plan;
}

test("pre-flight names a line that can take a device down, and Start waits for its yes (#120)", async () => {
  shell.answer("jobs_live", () => []);
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  mountPlan(withReload());
  await settle();

  const guarded = document.querySelector("[data-job-guarded]")!;
  const line = guarded.querySelector("[data-guarded-line='2']")!;
  expect(line.textContent).toContain("reload");
  expect(line.textContent).toContain("to r1, r2");
  expect(start().disabled).toBe(true);

  guarded
    .querySelector<HTMLInputElement>("[name=job-confirm-guarded]")!
    .click();
  await settle();
  expect(start().disabled).toBe(false);
  start().click();
  await settle();
  expect(shell.called("job_start")[0]?.args).toMatchObject({
    confirmedGuarded: true,
  });
});

test("a job with no such line asks nothing more (#120)", async () => {
  mountPlan(withLines());
  await settle();
  expect(document.querySelector("[data-job-guarded]")).toBe(null);
  expect(start().disabled).toBe(false);
});

test("pre-flight marks a host reached over telnet as unencrypted (#134)", async () => {
  const plan = planned(1, SNIPPET, true);
  plan.hosts = [
    { ...plan.hosts[0], protocol: "ssh" },
    { ...plan.hosts[0], id: "old.yaml", name: "old", protocol: "telnet" },
  ];
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const marked = (id: string) =>
    document.querySelector(`[data-job-host="${id}"] [data-job-unencrypted]`);
  expect(marked("r1.yaml")).toBeNull();
  expect(marked("old.yaml")?.textContent).toContain("telnet (unencrypted)");
});

test("pre-flight names a serial console's port and whether it logs out (#134)", async () => {
  const plan = planned(1, SNIPPET, true);
  plan.hosts = [
    { ...plan.hosts[0], protocol: "ssh" },
    {
      ...plan.hosts[0],
      id: "sw1.yaml",
      name: "sw1",
      protocol: "serial",
      serialPort: "COM3",
      logout: "exit",
    },
    {
      ...plan.hosts[0],
      id: "sw2.yaml",
      name: "sw2",
      protocol: "serial",
      serialPort: "COM4",
    },
  ];
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const row = (id: string) =>
    document.querySelector(`[data-job-host="${id}"]`)!;
  expect(row("r1.yaml").querySelector("[data-job-serial]")).toBeNull();
  expect(
    row("sw1.yaml").querySelector("[data-job-serial]")?.textContent,
  ).toContain("serial console on COM3");
  expect(
    row("sw1.yaml").querySelector("[data-job-logout]")?.textContent,
  ).toContain('"exit"');
  expect(row("sw1.yaml").querySelector("[data-job-no-logout]")).toBeNull();
  expect(
    row("sw2.yaml").querySelector("[data-job-no-logout]")?.textContent,
  ).toContain("no logout command");
  expect(row("sw2.yaml").querySelector("[data-job-unencrypted]")).toBeNull();
});

test("a host waiting for its serial port says which (#134)", () => {
  expect(
    stateText(
      { kind: "waitingForPort", port: "COM3" },
      {
        waiting: "Waiting",
        waitingForPort: "Waiting for its port",
        connecting: "Connecting",
        running: "Running",
        done: "Done",
        alreadyThere: "Already there",
        failed: "Failed",
        notTried: "Not tried",
        cancelled: "Cancelled",
      },
    ),
  ).toBe("Waiting for COM3");
});

test("a fetch job asks for the path and folder, plans them, and shows where each host's file goes", async () => {
  const step: JobStep = {
    kind: "fetchFile",
    path: "/flash/{{name}}-tech.tgz",
    folder: "C:/bundles",
    overwrite: false,
  };
  const plan = {
    ...planned(1, step, true),
    defaultParallel: 3,
  } as ShownPlan;
  plan.hosts = [
    {
      ...plan.hosts[0],
      platformInUse: undefined,
      destination: undefined,
      fetchFrom: "/flash/r1-tech.tgz",
      fetchInto: "C:/bundles/r1",
    } as never,
  ];
  shell.answer("job_plan", () => plan);
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "fetch",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: null,
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();

  const next = document.querySelector<HTMLButtonElement>(
    "[data-job-fetch-form] [data-job=plan]",
  )!;
  expect(next.disabled).toBe(true);
  const type = (name: string, value: string) => {
    const input = document.querySelector<HTMLInputElement>(`[name=${name}]`)!;
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  type("job-fetch-path", step.kind === "fetchFile" ? step.path : "");
  type("job-fetch-folder", "C:/bundles");
  await settle();
  expect(next.disabled).toBe(false);
  next.click();
  await settle();

  expect(shell.called("job_plan")[0]?.args).toMatchObject({ step });
  expect(
    document.querySelector("[data-job-fetch-path]")?.textContent,
  ).toContain("/flash/{{name}}-tech.tgz");
  const details = document.querySelector("[data-job-host='r1.yaml'] .details")!;
  expect(details.textContent).toContain("From /flash/r1-tech.tgz");
  expect(details.textContent).toContain("Into C:/bundles/r1");
  expect(
    document
      .querySelector<HTMLButtonElement>("[data-job=start]")!
      .textContent!.replace(/\s+/g, " "),
  ).toContain("Fetch from 1 host");
});

test("a snippet with steps shows its steps and how each host runs them, and pre-flight lists each step (#162)", async () => {
  inventory.workspace = {
    snippets: [
      { name: "Show", group: null, text: "show version" },
      {
        name: "Save",
        group: null,
        text: "",
        steps: {
          steps: [
            {
              send: "copy running-config startup-config",
              wait: { kind: "prompt" },
              timeoutSecs: null,
            },
          ],
          answers: [{ when: "[confirm]", send: "" }],
          stops: ["% Invalid input"],
          timeoutSecs: 30,
        },
      },
    ],
  } as unknown as WorkspaceView;
  try {
    const plan = planned(1, { ...SNIPPET, name: "Save" }, true);
    plan.hosts[0].lines = [
      { kind: "paging", text: "terminal length 0" },
      { kind: "step", text: "Whenever “[confirm]” shows: answer with Enter" },
      { kind: "step", text: "Whenever “% Invalid input” shows: stop" },
      {
        kind: "step",
        text: "1. Send “copy running-config startup-config”, wait for the prompt (up to 30 s)",
      },
    ];
    shell.answer("job_plan", () => plan);
    const subject = addDraft({
      workspace: rootAt("/ws"),
      kind: "snippet",
      target: { kind: "folder", path: "" },
      label: "lab",
      planned: null,
    });
    component = mount(JobTab, {
      target: document.body.appendChild(document.createElement("div")),
      props: { subject, onclose: () => {} },
    });
    await settle();

    // A snippet of lines: its text and the line-by-line note.
    expect(document.querySelector("[data-job-carry-on-note]")).not.toBe(null);
    expect(document.querySelector("[data-job-steps-note]")).toBe(null);
    const select =
      document.querySelector<HTMLSelectElement>("[name=job-snippet]")!;
    select.value = "Save";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    const text = document.querySelector(
      "[data-job-snippet-text]",
    )!.textContent!;
    expect(text).toContain("copy running-config startup-config");
    expect(text).toContain("stop at % Invalid input");
    expect(
      document.querySelector("[data-job-steps-note]")?.textContent,
    ).toContain("fails that host at that step");
    expect(document.querySelector("[data-job-carry-on-note]")).toBe(null);

    document.querySelector<HTMLButtonElement>("[data-job=plan]")!.click();
    await settle();
    expect(shell.called("job_plan")[0]?.args).toMatchObject({
      step: { kind: "snippet", name: "Save" },
    });
    document
      .querySelector<HTMLButtonElement>("[data-job-lines-toggle='r1.yaml']")!
      .click();
    await settle();
    const open = document.querySelector("[data-job-lines='r1.yaml']")!;
    expect(
      [...open.querySelectorAll("li")].map((li) => li.dataset.jobLineKind),
    ).toEqual(["paging", "step", "step", "step"]);
    expect(open.textContent).toContain(
      "1. Send “copy running-config startup-config”",
    );
  } finally {
    inventory.workspace = null;
  }
});

describe("a password one host refuses is not sent to the others (#488)", () => {
  /** A pre-flight of r1, r2 and r3. */
  function three(): ShownPlan {
    const plan = planned(1, SNIPPET, true);
    plan.hosts = ["r1", "r2", "r3"].map((name) => ({
      ...plan.hosts[0],
      id: `${name}.yaml`,
      name,
    }));
    return plan;
  }

  const anyway = () =>
    document.querySelector<HTMLInputElement>('[name="job-go-on-anyway"]');

  beforeEach(() => {
    liveJobs.jobs = [];
    shell.answer("jobs_live", () => []);
    shell.answer("jobs_forget_finished", () => null);
    shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  });

  test("a host whose login waits for another's names it (#622)", async () => {
    mountPlan(three());
    await settle();
    start().click();
    await settle();
    const live = liveJobs.jobs.find((job) => job.id === 1)!;
    const waits = (name: string) =>
      document.querySelector(
        `[data-job-result="${name}.yaml"] [data-job-waits]`,
      );
    const what = "r1 to accept the same password";
    for (const host of ["r1.yaml", "r2.yaml", "r3.yaml"])
      apply(live, { kind: "state", host, state: { kind: "connecting" } });
    for (const host of ["r2.yaml", "r3.yaml"])
      apply(live, { kind: "waitsFor", host, what });
    await settle();
    expect(waits("r1")).toBeNull();
    expect(waits("r2")?.textContent).toBe(`waits for ${what}`);
    expect(waits("r3")?.textContent).toBe(`waits for ${what}`);

    apply(live, { kind: "waitsFor", host: "r2.yaml", what: null });
    apply(live, {
      kind: "state",
      host: "r3.yaml",
      state: { kind: "cancelled" },
    });
    await settle();
    expect(waits("r2")).toBeNull();
    expect(waits("r3")).toBeNull();
  });

  test("the hosts that were not tried say so, and Go on anyway plans them again", async () => {
    const again = {
      ...three(),
      id: 7,
      hosts: three().hosts.slice(1),
    } as ShownPlan;
    shell.answer("job_run_again", () => ({
      target: { kind: "hosts", ids: ["r2.yaml", "r3.yaml"] },
      plan: again,
    }));
    mountPlan(three());
    await settle();
    expect(anyway()?.checked).toBe(false);
    start().click();
    await settle();
    expect(shell.called("job_start")[0]?.args).toMatchObject({
      goOnAnyway: false,
    });

    const reason = "r1 refused the password";
    const live = liveJobs.jobs.find((job) => job.id === 1)!;
    const refused = "the device refused the login";
    apply(live, {
      kind: "state",
      host: "r1.yaml",
      state: { kind: "failed", reason: refused },
    });
    for (const host of ["r2.yaml", "r3.yaml"])
      apply(live, { kind: "state", host, state: { kind: "notTried", reason } });
    await settle();
    // Not offered while hosts still run.
    expect(document.querySelector("[data-job-not-tried]")).toBeNull();
    live.finished = true;
    await settle();

    const row = document.querySelector('[data-job-result="r2.yaml"]');
    expect(row?.textContent).toContain("Not tried");
    expect(row?.querySelector("[data-job-reason]")?.textContent).toBe(reason);
    expect(document.body.textContent?.replace(/\s+/g, " ")).toContain(
      "0 done, 1 failed, 2 not tried of 3.",
    );
    expect(
      document.querySelector("[data-job-not-tried]")?.textContent,
    ).toContain("2 hosts were not tried");

    document.querySelector<HTMLButtonElement>("[data-job=anyway]")!.click();
    await settle();
    expect(shell.called("job_run_again")[0]?.args).toEqual({
      workspace: "/ws",
      run: "run-1",
      notTried: true,
    });
    const draft = Object.values(jobDrafts).find(
      (draft) => draft.planned?.id === 7,
    );
    expect(draft?.goOnAnyway).toBe(true);
    expect(draft?.workspace).toBe("/ws");
    expect(draft?.label).toBe("2 hosts");
  });

  test("a pre-flight opened with it has the box ticked, and starts so", async () => {
    const subject = addDraft({
      workspace: rootAt("/ws"),
      kind: "snippet",
      target: { kind: "hosts", ids: ["r2.yaml", "r3.yaml"] },
      label: "2 hosts",
      planned: three(),
      goOnAnyway: true,
    });
    component = mount(JobTab, {
      target: document.body.appendChild(document.createElement("div")),
      props: { subject, onclose: () => {} },
    });
    await settle();
    expect(anyway()?.checked).toBe(true);
    start().click();
    await settle();
    expect(shell.called("job_start")[0]?.args).toMatchObject({
      goOnAnyway: true,
    });
  });

  test("a job on one host has nothing to go on with", async () => {
    mountPlan(planned(1, SNIPPET, true));
    await settle();
    expect(anyway()).toBeNull();
  });
});

test("pre-flight names the hosts whose folder's settings have a problem (#514)", async () => {
  const names = Array.from({ length: 12 }, (_, i) => `r${i + 1}`);
  const plan = planned(1, SNIPPET, true);
  plan.folderProblems = [
    {
      file: "Site/_folder.yaml",
      message: "`keepalive` must be a number; it is left out",
      hosts: ["r1", "r2"],
    },
    { file: "_folder.yml", message: "it is not read", hosts: names },
  ];
  const subject = addDraft({
    workspace: rootAt("/ws"),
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

  const said = [...document.querySelectorAll("[data-job-folder-problem]")].map(
    (each) => each.textContent?.replace(/\s+/g, " ").trim(),
  );
  expect(said).toEqual([
    "Site/_folder.yaml: `keepalive` must be a number; it is left out. Hosts of this job below it: r1, r2.",
    `_folder.yml: it is not read. Hosts of this job below it: ${names.slice(0, 10).join(", ")} and 2 more.`,
  ]);
  // Advice only: the job can start.
  expect(start().disabled).toBe(false);
});

describe("the hosts with Legacy crypto on, for a script's libraries (#496)", () => {
  const SCRIPT: JobStep = { kind: "script", path: "show.py" };
  const notice = () => document.querySelector("[data-job-legacy-crypto]");
  const text = () => notice()?.textContent?.replace(/\s+/g, " ").trim();

  afterEach(() => {
    policy.view = null;
  });

  async function preflight(kind: JobKind, step: JobStep, legacy: boolean[]) {
    const plan = planned(1, step, true);
    plan.hosts = legacy.map((legacyCrypto, index) => ({
      ...plan.hosts[0],
      id: `r${index}.yaml`,
      name: `r${index}`,
      legacyCrypto: legacyCrypto || undefined,
    }));
    const subject = addDraft({
      workspace: rootAt("/ws"),
      kind,
      target: { kind: "folder", path: "" },
      label: "lab",
      planned: plan,
    });
    component = mount(JobTab, {
      target: document.body.appendChild(document.createElement("div")),
      props: { subject, onclose: () => {} },
    });
    await settle();
  }

  const forbids = (setting: string) =>
    (policy.view = {
      report: { settings: [{ setting, rule: "forbidden" }] },
      preferences: [],
      settings: [],
    } as unknown as PolicyView);

  test("pre-flight names them and says who logs in to them (#667)", async () => {
    await preflight("script", SCRIPT, [true, false, true]);
    expect(text()).toContain("2 hosts have Legacy crypto on: r0, r2.");
    expect(text()).toContain("enodix logs in to it for the script");
    expect(text()).toContain("legacy_login");
  });

  test("filling in says for which devices that works", async () => {
    await preflight("enrich", { kind: "enrich" }, [true]);
    expect(text()).toContain("1 host has Legacy crypto on: r0.");
    expect(text()).toContain("works for Cisco IOS, for NX-OS over SSH");
  });

  test("where scripts get no tunnels, it says what reaches them", async () => {
    forbids("script_tunnels");
    await preflight("script", SCRIPT, [true]);
    expect(text()).toContain("does not allow the tunnels");
    expect(text()).toContain("A snippet job reaches it");
    expect(text()).not.toContain("logs in to it for the script");
  });

  test("no other job is named where the organisation forbids it", async () => {
    forbids("legacy_crypto");
    await preflight("script", SCRIPT, [true]);
    expect(text()).toContain("Your organisation does not allow");
    expect(text()).not.toContain("snippet job");
  });

  test("nothing is said without such a host", async () => {
    await preflight("script", SCRIPT, [false]);
    expect(document.querySelector("[data-job-summary]")).not.toBe(null);
    expect(notice()).toBe(null);
  });
});

test("a job says which hosts' logins a coming release refuses once it ended (#497)", async () => {
  liveJobs.jobs = [];
  shell.answer("jobs_live", () => []);
  shell.answer("jobs_forget_finished", () => null);
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  const plan = planned(1, SNIPPET, true);
  mountPlan(plan);
  await settle();
  start().click();
  await settle();
  expect(document.querySelector("[data-login-warning]")).toBeNull();

  const [{ id, name }] = plan.hosts;
  apply(
    liveJobs.jobs.find((job) => job.id === 1)!,
    {
      kind: "finished",
      hosts: [
        {
          id,
          name,
          state: { kind: "done" },
          output: "",
          backup: null,
          exit_status: null,
          bytes: null,
          login_warnings: ["this device did not say that it accepts SHA-2"],
        },
      ],
    },
  );
  await settle();

  expect(
    document
      .querySelector("[data-login-warning]")
      ?.textContent?.replace(/\s+/g, " ")
      .trim(),
  ).toBe(`${name}: this device did not say that it accepts SHA-2.`);
  expect(
    document
      .querySelector("[data-job-progress]")
      ?.textContent?.replace(/\s+/g, " "),
  ).toContain("1 done, 0 failed of 1.");
});

test("a finished backup says which of its hosts fail a configuration check (#710)", async () => {
  liveJobs.jobs = [];
  shell.answer("jobs_live", () => []);
  shell.answer("jobs_forget_finished", () => null);
  shell.answer("job_start", () => ({ id: 1, run: "run-1" }));
  shell.answer("checks_run", () => ({
    rules: [
      {
        rule: "Clock",
        why: "",
        problem: null,
        results: [
          {
            host: "r1.yaml",
            outcome: "failed",
            reason: null,
            findings: [],
            more: 0,
            new: true,
          },
        ],
      },
    ],
    backups: [],
  }));
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "backup",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: planned(1, { kind: "configBackup" }, true),
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();
  start().click();
  await settle();
  const said = () => document.querySelector("[data-backup-checks]");
  expect(said()).toBeNull();
  apply(
    liveJobs.jobs.find((job) => job.id === 1)!,
    {
      kind: "finished",
      hosts: [],
    },
  );
  await settle();
  expect(said()?.textContent).toContain("r1.yaml (Clock)");
});

test("a script does not start where the policy forbids script jobs, and filling in does (#176)", async () => {
  policy.view = {
    report: { settings: [{ setting: "script_jobs", rule: "forbidden" }] },
    preferences: [],
    settings: [],
  } as unknown as PolicyView;
  python.view = { status: { kind: "ready" } } as unknown as PythonView;
  shell.answer("python_status", () => python.view);
  const show = async (kind: JobKind, step: JobStep) => {
    const subject = addDraft({
      workspace: rootAt("/ws"),
      kind,
      target: { kind: "folder", path: "" },
      label: "lab",
      planned: planned(1, step, true),
    });
    if (component) await unmount(component);
    component = mount(JobTab, {
      target: document.body.appendChild(document.createElement("div")),
      props: { subject, onclose: () => {} },
    });
    await settle();
  };
  const note = () => document.querySelector("[data-held=script_jobs]");

  await show("script", { kind: "script", path: "show.py" });
  expect(note()?.textContent).toContain(
    "Your organisation does not allow jobs that run a script",
  );
  expect(start().disabled).toBe(true);

  await show("enrich", { kind: "enrich" });
  expect(note()).toBeNull();
  expect(start().disabled).toBe(false);

  python.view = null;
  policy.view = null;
});

/** A pre-flight whose planning again waits for `answers`. */
async function replanning() {
  const answers: Pending<ShownPlan>[] = [];
  shell.answer("job_plan", () => {
    answers.push(pending<ShownPlan>());
    return answers[answers.length - 1].promise;
  });
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "snippet",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: planned(1, SNIPPET, true),
  });
  component = mount(JobTab, {
    target: document.body.appendChild(document.createElement("div")),
    props: { subject, onclose: () => {} },
  });
  await settle();
  const time = async (name: string, value: string) => {
    const field = document.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
  };
  return { answers, time };
}

test("a time changed while the job is planned again is planned too", async () => {
  const { answers, time } = await replanning();
  await time("job-quiet-timeout", "300");
  await time("job-command-timeout", "7200");
  answers[0].resolve(planned(2, SNIPPET, true));
  await settle();
  expect(shell.called("job_plan")[1]?.args).toMatchObject({
    settings: { quietTimeout: 300, commandTimeout: 7200 },
  });
  expect(start().disabled).toBe(true);
  answers[1].resolve(planned(3, SNIPPET, true));
  await settle();
  expect(start().disabled).toBe(false);
});

test("a plan is not started with a time it was not made with", async () => {
  const { answers, time } = await replanning();
  await time("job-quiet-timeout", "300");
  answers[0].reject("the workspace cannot be read");
  await settle();
  expect(start().disabled).toBe(true);
  document.querySelector<HTMLButtonElement>("[data-job=replan]")!.click();
  await settle();
  answers[1].resolve(planned(2, SNIPPET, true));
  await settle();
  expect(start().disabled).toBe(false);
});
