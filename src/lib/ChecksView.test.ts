// The rules for configurations in their tab (#710): what they found, the form
// that makes and changes them, and a finding opened at its line.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ChecksView from "./ChecksView.svelte";
import ConfigHistory from "./ConfigHistory.svelte";
import type { CheckReport, CheckRule } from "./checks";
import { configAt, inventory } from "./inventory.svelte";
import { unsavedForms } from "./leftBehind.svelte";
import { setViewOpener } from "./views";
import type { WorkspaceView } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

const PART = {
  platforms: ["ios"],
  each: null,
  when: [],
  unless: [],
  mustHave: ["ntp server 10.0.0.1"],
  mustNotHave: [],
  nothingElse: ["ntp server *"],
};
const CLOCK: CheckRule = {
  name: "Clock",
  why: "Logs need it",
  enabled: true,
  scope: { kind: "folder", path: "" },
  parts: [PART],
  exceptions: [],
};
const NEWEST = "2026-12-27_10-00-00Z";
const REPORT: CheckReport = {
  rules: [
    {
      rule: "Clock",
      why: "Logs need it",
      problem: null,
      results: [
        {
          host: "r1.yaml",
          outcome: "failed",
          reason: null,
          findings: [{ message: "ntp server 10.0.0.9 is there", line: 2 }],
          more: 0,
          new: true,
        },
        {
          host: "r2.yaml",
          outcome: "passed",
          reason: null,
          findings: [],
          more: 0,
          new: false,
        },
        {
          host: "r3.yaml",
          outcome: "notChecked",
          reason: "it has no backup yet",
          findings: [],
          more: 0,
          new: false,
        },
      ],
    },
  ],
  backups: ["r1.yaml", "r2.yaml"].map((host) => ({
    host,
    versions: 1,
    newest: NEWEST,
    lastBackup: NEWEST,
    last: "first",
  })),
};

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let revision = 1;

const holding = (rules: CheckRule[]): WorkspaceView => ({
  ...workspaceView(
    "/w",
    ["r1", "r2", "r3"].map((name) => ({ id: `${name}.yaml`, name })),
    ++revision,
  ),
  platforms: ["ios", "junos"].map((name) => ({
    definition: { name },
  })) as unknown as WorkspaceView["platforms"],
  platform_names: Object.fromEntries(
    [
      ["ios", "ios"],
      ["cisco_ios", "ios"],
      ["junos", "junos"],
    ].map(([name, definition]) => [name, { definition, usable: true }]),
  ),
  check_rules: rules.map((rule) => ({ rule, problem: null })),
});

async function show(rules: CheckRule[]) {
  inventory.workspace = holding(rules);
  component = mount(ChecksView, { target: document.body });
  await settle();
}

beforeEach(() => {
  shell = fakeShell();
  shell.answer("checks_run", ({ rules }) =>
    rules || inventory.workspace?.check_rules.some(({ rule }) => rule.enabled)
      ? REPORT
      : { rules: [], backups: [] },
  );
  shell.answer("checks_examples", () => [CLOCK]);
  shell.answer("check_rule_save", ({ rule }) => ({
    workspace: holding([rule as CheckRule]),
    result: null,
  }));
});

afterEach(() => {
  if (component) void unmount(component);
  component = null;
  inventory.workspace = null;
  configAt.current = null;
  vi.restoreAllMocks();
});

const find = (selector: string) =>
  document.querySelector<HTMLElement>(selector);
async function click(selector: string) {
  find(selector)!.click();
  await settle();
}
async function type(name: string, value: string) {
  const field = find(`[name="${name}"]`) as HTMLInputElement;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
}
const count = (outcome: string) =>
  find(`[data-check-count=${outcome}]`)?.textContent?.replace(/\s+/g, " ");

test("a rule shows what failed, what passed and what was not looked at", async () => {
  await show([CLOCK]);
  expect(count("failed")).toBe("1 failed (1 new)");
  expect(count("passed")).toBe("1 passed");
  expect(count("notChecked")).toBe("1 not checked");
  await click("[data-check-fold=Clock]");
  expect(find("[data-check-finding]")?.textContent).toContain("10.0.0.9");
  expect(find("[data-check-group=notChecked]")?.textContent).toContain(
    "it has no backup yet",
  );
  await type("checks-query", "r3");
  expect(find("[data-check-finding]")).toBeNull();
});

test("a finding opens the backup at its line", async () => {
  await show([CLOCK]);
  const opened = vi.fn();
  setViewOpener(opened);
  await click("[data-check-fold=Clock]");
  await click("[data-check-line='2']");
  expect(opened).toHaveBeenCalledWith({ view: "configs", subject: "r1.yaml" });
  void unmount(component!);

  shell.answer("config_versions", () => [
    { id: NEWEST, lines: 3, bytes: 30 },
    { id: "2026-12-26_10-00-00Z", lines: 3, bytes: 30 },
  ]);
  shell.answer(
    "config_version",
    () => "hostname r1\nntp server 10.0.0.9\nend\n",
  );
  shell.answer("config_backed_up", () => []);
  shell.answer("config_diff", () => []);
  const scrolled = vi.fn();
  Element.prototype.scrollIntoView = scrolled;
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  const text = find("[data-config-text]")!;
  expect(text.hidden).toBe(false);
  expect(text.textContent).toBe("hostname r1\nntp server 10.0.0.9\nend\n");
  expect(find("[data-config-line='2']")?.textContent).toBe(
    "ntp server 10.0.0.9",
  );
  expect(scrolled).toHaveBeenCalled();
  expect(configAt.current).toBeNull();
});

test("a new rule starts from an example, is tried, and saved as the user's own", async () => {
  await show([]);
  expect(find("[data-checks-empty]")).not.toBeNull();
  await click("[data-checks=new]");
  await click("[data-check-example=Clock]");
  expect(unsavedForms()).toEqual([]);
  await type("check-mustHave-0", " ntp server 10.0.0.7 \n\n");
  expect(unsavedForms()).toEqual(["the form for a new configuration check"]);
  await click("[data-check=try]");
  expect(shell.called("checks_run").at(-1)!.args).toMatchObject({
    rules: [{ parts: [{ mustHave: ["ntp server 10.0.0.7"] }] }],
  });
  expect(find("[data-check-tried]")?.textContent).toContain("10.0.0.9");
  expect(shell.called("check_rule_save")).toEqual([]);
  await click("[data-check=save]");
  expect(shell.called("check_rule_save")[0].args).toMatchObject({
    shown: null,
    rule: { name: "Clock", parts: [{ mustHave: ["ntp server 10.0.0.7"] }] },
  });
  expect(find("[data-check-form]")).toBeNull();
  expect(find("[data-check-rule=Clock]")).not.toBeNull();
});

test("a platform is in one part only, whichever of its names the rule uses", async () => {
  const other = { ...PART, platforms: ["junos"] };
  await show([
    { ...CLOCK, parts: [{ ...PART, platforms: ["cisco_ios"] }, other] },
  ]);
  await click("[data-check=edit]");
  const box = (part: number, name: string) =>
    find(
      `[name=check-platform-${part}][value=${name}]`,
    ) as unknown as HTMLInputElement;
  expect(box(0, "ios").checked).toBe(true);
  expect(box(1, "ios").disabled).toBe(true);
  box(0, "ios").click();
  await settle();
  expect(box(1, "ios").disabled).toBe(false);
});

test("a rule is turned off, and an exception is made of a host with the reason", async () => {
  await show([CLOCK]);
  await click("[data-check-fold=Clock]");
  await click("[data-check-except='r1.yaml']");
  await type("check-exception-reason", "Replaced in May");
  await click("[data-check=except]");
  expect(shell.called("check_rule_save")[0].args).toMatchObject({
    shown: CLOCK,
    rule: { exceptions: [{ host: "r1.yaml", reason: "Replaced in May" }] },
  });
  await click("[name=check-on]");
  expect(shell.called("check_rule_save")[1].args).toMatchObject({
    rule: { enabled: false },
  });
  expect(count("failed")).toBeUndefined();
});

test("a rule changed on disk under the form is asked about, not saved over", async () => {
  await show([CLOCK]);
  await click("[data-check=edit]");
  await type("check-why", "Because");
  const pulled = { ...CLOCK, exceptions: [{ host: "r2.yaml", reason: "lab" }] };
  inventory.workspace = holding([pulled]);
  await settle();
  const question = find("[data-changed-on-disk]");
  expect(question?.textContent).toContain("r2.yaml: lab");
  await click("[data-changed-keep=mine]");
  await click("[data-check=save]");
  expect(shell.called("check_rule_save")[0].args).toMatchObject({
    shown: pulled,
    rule: { why: "Because", exceptions: [] },
  });
});

test("deleting a rule asks first", async () => {
  await show([CLOCK]);
  await click("[data-check=delete]");
  expect(inventory.dialog?.message).toContain("Clock");
  expect(shell.called("check_rule_delete")).toEqual([]);
  inventory.dialog = null;
});
