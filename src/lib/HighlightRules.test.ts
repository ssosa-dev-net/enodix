// The highlight rules' form and switches while the rules change on disk
// (#521): nothing a git pull brought is saved over without a question.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import HighlightRules from "./HighlightRules.svelte";
import { inventory } from "./inventory.svelte";
import { unsavedForms } from "./leftBehind.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";
import type { HighlightRule, WorkspaceView } from "./workspace";

const IDLE = { name: "idle", pattern: "Idle", color: "red", enabled: true };
const PULLED = { ...IDLE, color: "green" };

let shell: FakeShell;
let component: ReturnType<typeof mount>;
let revision = 1;

const holding = (rule: HighlightRule): WorkspaceView => ({
  ...workspaceView("/w", [], ++revision),
  highlight_rules: [{ rule, source: "workspace", error: null }],
});
async function reload(rule: HighlightRule) {
  inventory.workspace = holding(rule);
  await settle();
}

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("highlight_rule_save", ({ rule }) => ({
    workspace: holding(rule as HighlightRule),
    result: null,
  }));
  inventory.workspace = holding(IDLE);
  component = mount(HighlightRules, {
    target: document.body,
    props: { onclose: () => {} },
  });
  await settle();
});

afterEach(() => {
  void unmount(component);
  inventory.workspace = null;
});

async function click(selector: string) {
  document.querySelector<HTMLElement>(selector)!.click();
  await settle();
}
const input = (name: string) =>
  document.querySelector<HTMLInputElement>(`[name=${name}]`)!;
async function type(name: string, value: string) {
  input(name).value = value;
  input(name).dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
}
const question = () => document.querySelector("[data-changed-on-disk]");

test("a rule that changes on disk under the form is asked about, not saved over", async () => {
  await click("[data-rule=edit]");
  await type("rule-pattern", "Idle|Down");
  await reload(PULLED);
  expect(question()?.textContent).toContain("Colour");
  expect(question()?.textContent).toContain("green");
  await click("[data-changed-keep=mine]");
  await click("[data-rule=save]");
  expect(shell.called("highlight_rule_save")[0].args).toMatchObject({
    shown: PULLED,
    rule: { ...IDLE, pattern: "Idle|Down" },
  });
  expect(document.querySelector("[data-rule-form]")).toBeNull();
});

test("theirs fills the form", async () => {
  shell.answer("highlight_rule_save", () => {
    throw { changedOnDisk: { why: "it changed", now: PULLED } };
  });
  await click("[data-rule=edit]");
  await type("rule-pattern", "Idle|Down");
  await click("[data-rule=save]");
  await click("[data-changed-keep=theirs]");
  expect(question()).toBeNull();
  expect(input("rule-pattern").value).toBe("Idle");
  expect(input("rule-color").value).toBe("green");
});

test("a rule nobody edited shows as it is now", async () => {
  await click("[data-rule=edit]");
  await reload(PULLED);
  expect(question()).toBeNull();
  expect(input("rule-color").value).toBe("green");
});

test("a save refused after its form was left does not fill the next form", async () => {
  let refuse!: (failure: unknown) => void;
  shell.answer(
    "highlight_rule_save",
    () => new Promise((_, reject) => (refuse = reject)),
  );
  const DOWN = { ...IDLE, name: "down", pattern: "Down" };
  inventory.workspace = {
    ...holding(IDLE),
    highlight_rules: [IDLE, DOWN].map((rule) => ({
      rule,
      source: "workspace" as const,
      error: null,
    })),
  };
  await settle();
  await click("[data-rule=edit]");
  await type("rule-pattern", "Idle|Down");
  await click("[data-rule=save]");
  document
    .querySelector("[data-rule-form]")!
    .dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  await settle();
  document.querySelectorAll<HTMLElement>("[data-rule=edit]")[1].click();
  await settle();
  refuse({ changedOnDisk: { why: "idle was changed", now: PULLED } });
  await settle();
  expect(question()).toBeNull();
  expect(input("rule-name").value).toBe("down");
  expect(input("rule-pattern").value).toBe("Down");
  expect(document.querySelector("[data-rule-error-message]")?.textContent).toBe(
    "idle was changed",
  );
});

test("a rule gone from the disk and back is asked about again", async () => {
  await click("[data-rule=edit]");
  await type("rule-pattern", "Idle|Down");
  inventory.workspace = { ...holding(IDLE), highlight_rules: [] };
  await settle();
  expect(question()?.textContent).toContain("no longer on disk");
  await click("[data-changed-keep=mine]");
  await reload(PULLED);
  expect(question()?.textContent).toContain("green");
  expect(input("rule-pattern").value).toBe("Idle|Down");
  await click("[data-changed-keep=mine]");
  await click("[data-rule=save]");
  expect(shell.called("highlight_rule_save")[0].args.shown).toEqual(PULLED);
});

test("a switch refused because the rule changed goes back and says why", async () => {
  shell.answer("highlight_rule_save", () => {
    throw { changedOnDisk: { why: "the rule was changed", now: PULLED } };
  });
  await click("[name=rule-enabled]");
  expect(shell.called("highlight_rule_save")[0].args).toMatchObject({
    shown: IDLE,
    rule: { ...IDLE, enabled: false },
  });
  expect(input("rule-enabled").checked).toBe(true);
  expect(document.querySelector("[data-rule-error-message]")?.textContent).toBe(
    "the rule was changed",
  );
  // The form opened next has nothing to ask.
  await click("[data-rule=edit]");
  expect(question()).toBeNull();
});

test("the form has the keyboard as it opens", async () => {
  await click("[data-rule=new]");
  expect(document.activeElement).toBe(input("rule-name"));
  await click("[data-rule-form] button[type=button]");

  // The name of a built-in rule stays.
  inventory.workspace = {
    ...holding(IDLE),
    highlight_rules: [{ rule: IDLE, source: "builtIn", error: null }],
  };
  await settle();
  await click("[data-rule=edit]");
  expect(document.activeElement).toBe(input("rule-pattern"));
});

test("a form is unsaved once something in it was changed", async () => {
  expect(unsavedForms()).toEqual([]);
  await click("[data-rule=new]");
  expect(unsavedForms()).toEqual([]);
  await type("rule-pattern", "Down");
  expect(unsavedForms()).toEqual(["the form for a new highlight rule"]);
  await click("[data-rule-form] button[type=button]");
  expect(unsavedForms()).toEqual([]);

  await click("[data-rule=edit]");
  expect(unsavedForms()).toEqual([]);
  await type("rule-pattern", "Idle|Down");
  expect(unsavedForms()).toEqual(["the form for the highlight rule idle"]);
  await click("[data-rule=save]");
  expect(unsavedForms()).toEqual([]);
});
