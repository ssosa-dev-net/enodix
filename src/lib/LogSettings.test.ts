// The Preferences view's session log section (#151): the folder and the
// file name template are per computer; a folder the open workspace suggests
// is offered with a question and used only after the user's yes; a
// template the core refuses says why and is not saved.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import LogSettingsSection from "./LogSettings.svelte";
import type { LogSettings } from "./logs";
import { preferences } from "./preferences.svelte";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

const BASE: LogSettings = {
  defaultFolder: "C:\\Users\\me\\AppData\\Local\\enodix\\logs",
  root: {
    folder: "C:\\Users\\me\\AppData\\Local\\enodix\\logs",
    source: "default",
    problem: null,
    suggestion: null,
  },
  fields: [
    ["host", "the host's name"],
    ["ticket", "asked when the session opens"],
  ],
  defaultTemplate: "{date}_{time}",
  copies: { folder: null, syslog: null },
  copiesProblem: null,
};

async function start(settings: LogSettings) {
  document.body.innerHTML = "";
  shell = fakeShell();
  shell.answer("log_settings", () => settings);
  shell.answer("log_file_name_preview", (args) => {
    const template = args.template as string;
    return template.includes("{nothing}")
      ? { example: null, error: "there is no field {nothing}" }
      : { example: `${template || "{date}"}.log`, error: null };
  });
  shell.answer("preferences_save", (args) => args.preferences);
  shell.answer("log_folder_approve", () => null);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(LogSettingsSection, { target });
  flushSync();
  await settle();
}

beforeEach(() => {
  preferences.current.logFolder = "";
  preferences.current.logFileName = "";
  preferences.current.logCopyFolder = "";
  preferences.current.logSyslog = "";
  preferences.error = null;
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";
const input = (name: string) =>
  document.querySelector<HTMLInputElement>(`[name="${name}"]`)!;

async function change(field: HTMLInputElement, value: string) {
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  field.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
  await settle();
}

test("it says where logs go now and whose choice that is", async () => {
  await start(BASE);
  expect(text("[data-log-folder-now]")).toContain(BASE.defaultFolder);
  expect(text("[data-log-folder-now]")).toContain("the app's own folder");
  expect(input("preference-log-folder").placeholder).toBe(BASE.defaultFolder);
});

test("the folder is saved as a preference of this computer", async () => {
  await start(BASE);
  await change(input("preference-log-folder"), "  D:\\logs ");
  const saved = shell.called("preferences_save");
  expect(saved).toHaveLength(1);
  expect((saved[0].args.preferences as { logFolder: string }).logFolder).toBe(
    "D:\\logs",
  );
});

test("a file name template is shown with an example and saved", async () => {
  await start(BASE);
  await change(input("preference-log-file-name"), "{ticket}_{host}");
  expect(text("[data-log-name-example]")).toContain("{ticket}_{host}.log");
  const saved = shell.called("preferences_save");
  expect(
    (saved.at(-1)!.args.preferences as { logFileName: string }).logFileName,
  ).toBe("{ticket}_{host}");
});

test("a template the core refuses says why and is not saved", async () => {
  await start(BASE);
  await change(input("preference-log-file-name"), "{nothing}");
  expect(text("[data-log-name-error]")).toContain(
    "there is no field {nothing}",
  );
  expect(shell.called("preferences_save")).toHaveLength(0);
});

test("a folder the workspace suggests is asked about, and approved only on a click", async () => {
  const suggested = "\\\\share\\team\\logs";
  await start({
    ...BASE,
    root: {
      ...BASE.root,
      suggestion: { path: suggested, approved: false, problem: null },
    },
  });
  const asking = document.querySelector('[data-log-suggestion="asking"]');
  expect(asking?.textContent).toContain(suggested);
  expect(asking?.textContent).toContain("only if you say yes");
  // Nothing was approved by showing it.
  expect(shell.called("log_folder_approve")).toHaveLength(0);

  document
    .querySelector<HTMLButtonElement>("[data-log-suggestion-approve]")!
    .click();
  await settle();
  const approvals = shell.called("log_folder_approve");
  expect(approvals).toHaveLength(1);
  expect(approvals[0].args.path).toBe(suggested);
});

test("an approved suggestion is said, and one that cannot be used says why", async () => {
  await start({
    ...BASE,
    root: {
      ...BASE.root,
      source: "workspace",
      suggestion: { path: "/srv/logs", approved: true, problem: null },
    },
  });
  expect(text('[data-log-suggestion="approved"]')).toContain("you approved it");
  expect(document.querySelector("[data-log-suggestion-approve]")).toBeNull();
  unmount(component!);
  component = null;

  await start({
    ...BASE,
    root: {
      ...BASE.root,
      suggestion: {
        path: "logs/here",
        approved: false,
        problem: "it is not a full path",
      },
    },
  });
  expect(text("[data-log-suggestion-problem]")).toContain(
    "it is not a full path",
  );
  expect(document.querySelector("[data-log-suggestion-approve]")).toBeNull();
});

const CHECKED = {
  folder: BASE.defaultFolder,
  copy: false,
  passed: true,
  days: 2,
  entries: 9,
  unchanged: 3,
  findings: [],
  unfinished: [],
  notCopied: [],
  numbered: [],
  deleted: [],
  earlier: [],
  last: { file: "2026-12-22.jsonl", at: null, hash: "ab".repeat(32) },
  runs: {
    unchanged: 0,
    unfinished: [],
    notWhole: [],
    deleted: [],
    elsewhere: [],
    notRecorded: 0,
    actions: 0,
  },
  configs: {
    unchanged: 0,
    deleted: [],
    gone: [],
    elsewhere: [],
    notRecorded: 0,
  },
};

async function runCheck() {
  document.querySelector<HTMLButtonElement>("[data-log-check-run]")!.click();
  flushSync();
  await settle();
}

test("the logs are checked on request, and the last hash is shown to keep", async () => {
  await start(BASE);
  shell.answer("logs_check", () => ({
    ...CHECKED,
    unfinished: ["quick connect/r1/\u202Ea.log"],
    earlier: ["b.log", "c.log"],
  }));
  expect(document.querySelector("[data-log-check]")).toBeNull();
  await runCheck();
  expect(text("[data-log-check=passed]")).toContain(
    "3 logs unchanged since written",
  );
  expect(text("[data-log-check-uncovered]")).toContain("1 log with no end");
  expect(text("[data-log-check-uncovered]")).toContain(
    "quick connect/r1/\\u{202E}a.log",
  );
  expect(text("[data-log-check-earlier]")).toContain("2 logs from before");
  expect(text("[data-log-check-last]")).toContain("9 entries of 2 days");
  expect(text("[data-log-check-last]")).toContain("2026-12-22.jsonl");
  expect(text("[data-log-check-last]")).toContain("ab".repeat(32));
  expect(text("[data-log-check-last]")).toContain("not signed");
});

test("the job runs of the record are checked with the logs", async () => {
  await start(BASE);
  shell.answer("logs_check", () => ({
    ...CHECKED,
    passed: false,
    findings: [
      {
        kind: "changed",
        file: "jobs/lab/2026-12-22_10-00-00/output/r1.txt",
        detail:
          "the job config backup on all hosts: the output is not what was written",
      },
    ],
    runs: {
      unchanged: 2,
      unfinished: ["lab/2026-12-22_11-00-00"],
      notWhole: ["lab/2026-12-22_12-00-00"],
      deleted: [
        {
          run: "lab/1",
          what: null,
          at: "2026-12-22",
          why: "user",
          changed: true,
        },
        {
          run: "lab/2",
          what: "config backup",
          at: "2026-12-22",
          why: "age",
          changed: false,
        },
      ],
      elsewhere: [
        { computer: "NOC-2", folder: "/jobs", runs: 3 },
        { computer: null, folder: null, runs: 1 },
      ],
      notRecorded: 5,
      actions: 7,
    },
  }));
  await runCheck();
  expect(text("[data-log-check=differs]")).toContain(
    "1 thing is not as recorded; 3 logs and 2 job runs unchanged",
  );
  expect(text("[data-log-check-finding=changed]")).toContain(
    "jobs/lab/2026-12-22_10-00-00/output/r1.txt",
  );
  const runs = (what: string) => text(`[data-log-check-runs="${what}"]`);
  expect(runs("unfinished")).toContain("1 job run with no end recorded");
  expect(runs("not-whole")).toContain("1 job run with a file that could not");
  expect(runs("deleted")).toContain("2 job runs deleted by hand or by age");
  expect(runs("deleted")).toContain("1 of them after its description");
  expect(runs("elsewhere")).toContain("4 job runs kept on another computer");
  expect(runs("not-recorded")).toContain("5 job runs this record does not");
});

test("the versions in the config history are checked with the logs (#617)", async () => {
  await start(BASE);
  shell.answer("logs_check", () => ({
    ...CHECKED,
    passed: false,
    findings: [
      {
        kind: "changed",
        file: "configs/lab/Site/r1/2026-12-22_10-00-00Z.txt",
        detail: "not the configuration that was kept, 2026-12-22T10:00:00Z",
      },
    ],
    runs: { ...CHECKED.runs, unchanged: 1 },
    configs: {
      unchanged: 4,
      deleted: [{ file: "lab/r1/a.txt", at: "2026-12-22" }],
      gone: ["lab/r2/\u202Eb.txt"],
      elsewhere: [
        { computer: "NOC-2", folder: "/configs", versions: 2 },
        { computer: "NOC-3", folder: "/configs", versions: 1 },
      ],
      notRecorded: 5,
    },
  }));
  await runCheck();
  expect(text("[data-log-check=differs]")).toContain(
    "1 thing is not as recorded; 3 logs, 1 job run and 4 config versions unchanged",
  );
  expect(text("[data-log-check-finding=changed]")).toContain(
    "configs/lab/Site/r1/2026-12-22_10-00-00Z.txt",
  );
  const configs = (what: string) => text(`[data-log-check-configs="${what}"]`);
  expect(configs("deleted")).toContain("1 config version deleted by the app");
  expect(configs("gone")).toContain("1 config version");
  expect(configs("gone")).toContain("lab/r2/\\u{202E}b.txt");
  expect(configs("elsewhere")).toContain("3 config versions kept on another");
  expect(configs("not-recorded")).toContain("5 config versions this record");
});

test("a check of a copy names what was never copied", async () => {
  await start(BASE);
  shell.answer("logs_check", () => ({
    ...CHECKED,
    copy: true,
    notCopied: ["quick connect/r1/open.log"],
    earlier: ["b.log"],
  }));
  await runCheck();
  expect(text("[data-log-check-not-copied]")).toContain(
    "quick connect/r1/open.log",
  );
  expect(text("[data-log-check-earlier]")).toContain("Not copied: 1 log");
  expect(document.querySelector("[data-log-check-uncovered]")).toBeNull();
});

test("what is not as recorded is named, hidden characters written out", async () => {
  await start(BASE);
  const added = Array.from({ length: 24 }, (_, n) => ({
    kind: "added",
    file: `quick connect/r1/${n}.log`,
    detail: "not in the record",
  }));
  shell.answer("logs_check", () => ({
    ...CHECKED,
    passed: false,
    findings: [
      {
        kind: "missing",
        file: "workspaces/lab/r1/\u202Egol.log",
        detail: "in the record of 2026-12-22, but not in the folder",
      },
      ...added,
    ],
  }));
  await runCheck();
  expect(text("[data-log-check=differs]")).toContain("25 things are not");
  expect(text("[data-log-check-finding=missing]")).toContain(
    "workspaces/lab/r1/\\u{202E}gol.log",
  );
  expect(document.querySelectorAll("[data-log-check-finding]").length).toBe(20);
  expect(text("[data-log-check=differs]")).toContain("And 5 more");
});

test("a folder that cannot be checked, or has no record yet, says so", async () => {
  await start(BASE);
  shell.answer("logs_check", () => ({
    ...CHECKED,
    passed: false,
    days: 0,
    last: null,
  }));
  await runCheck();
  expect(text("[data-log-check=none]")).toContain("nothing to check");
  shell.answer("logs_check", () => {
    throw new Error("the logs cannot be checked: access denied");
  });
  await runCheck();
  expect(text("[data-log-check=failed]")).toContain("access denied");
});

test("the places for copies are saved, and how copying goes is said", async () => {
  let settings = BASE;
  await start(BASE);
  shell.answer("log_settings", () => settings);
  expect(document.querySelector("[data-log-copy-warning]")).toBeNull();
  settings = {
    ...BASE,
    copies: {
      folder: {
        target: "S:\\logs",
        warning: null,
        problem: "the network path was not found",
        leftOut: "quick connect/r1/a.log: it cannot be read (and 2 more)",
        lost: 0,
      },
      syslog: {
        target: "udp://10.0.0.9:514",
        warning: "UDP is not encrypted",
        problem: null,
        leftOut: null,
        lost: 12,
      },
    },
  };
  await change(input("preference-log-copy-folder"), " S:\\logs ");
  await change(input("preference-log-syslog"), "udp://10.0.0.9");
  const saved = shell.called("preferences_save").at(-1)!.args.preferences;
  expect(saved).toMatchObject({
    logCopyFolder: "S:\\logs",
    logSyslog: "udp://10.0.0.9",
  });
  expect(text("[data-log-copy-problem=folder]")).toContain(
    "the network path was not found",
  );
  expect(text("[data-log-copy-left-out=folder]")).toContain(
    "quick connect/r1/a.log: it cannot be read (and 2 more)",
  );
  expect(document.querySelector("[data-log-copy-problem=syslog]")).toBeNull();
  expect(text("[data-log-copy-warning=syslog]")).toContain("not encrypted");
  expect(text("[data-log-copy-lost=syslog]")).toContain("12 lines were");
});

test("while it is open, only how copying goes is asked for again", async () => {
  // The settings are read from the workspace, which can be on a share that
  // does not answer.
  const target = { warning: null, problem: null, leftOut: null, lost: 0 };
  const syslog = { ...target, target: "tls://logs.example.com:6514" };
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    preferences.current.logSyslog = "tls://logs.example.com";
    await start({ ...BASE, copies: { folder: null, syslog } });
    const read = shell.called("log_settings").length;
    shell.answer("log_copy_status", () => ({
      folder: null,
      syslog: { ...syslog, problem: "the server closed the connection" },
    }));
    expect(document.querySelector("[data-log-copy-problem]")).toBeNull();
    await vi.advanceTimersByTimeAsync(10_000);
    await settle();
    expect(text("[data-log-copy-problem=syslog]")).toContain(
      "the server closed the connection",
    );
    expect(shell.called("log_copy_status").length).toBeGreaterThan(1);
    expect(shell.called("log_settings").length).toBe(read);
  } finally {
    vi.useRealTimers();
  }
});

test("a place the core refuses is said beside the field and not kept", async () => {
  await start(BASE);
  shell.answer("preferences_save", () => {
    throw new Error("copies is not a full path");
  });
  shell.answer("preferences_get", () => ({
    ...preferences.current,
    logCopyFolder: "",
  }));
  await change(input("preference-log-copy-folder"), "copies");
  expect(text("[data-log-copy-refused]")).toContain("not a full path");
  expect(input("preference-log-copy-folder").value).toBe("");
});

// The approvals and the folders are on a disk that can be slow (#494).
test("the folder shown is the one read last, whichever answers last", async () => {
  await start(BASE);
  const chosen = (folder: string): LogSettings => ({
    ...BASE,
    root: { ...BASE.root, folder, source: "preference" },
  });
  const reads: Pending<unknown>[] = [];
  shell.answer("log_settings", () => {
    const read = pending<unknown>();
    reads.push(read);
    return read.promise;
  });
  await change(input("preference-log-folder"), "E:\\first");
  await settle();
  await change(input("preference-log-folder"), "E:\\second");
  await settle();
  expect(reads).toHaveLength(2);
  reads[1]!.resolve(chosen("E:\\second"));
  await settle();
  reads[0]!.resolve(chosen("E:\\first"));
  await settle();
  expect(text("[data-log-folder-now]")).toContain("E:\\second");
});
