// How long job runs are kept (#510): a number that would delete runs now is
// saved only after the user's yes; one that deletes nothing is saved as it
// is typed.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import RunRetention from "./RunRetention.svelte";
import { preferences } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let old = 0;

beforeEach(async () => {
  old = 0;
  preferences.current.runKeepDays = 0;
  shell = fakeShell();
  shell.answer("job_runs_older_than", () => old);
  shell.answer("preferences_save", (args) => args.preferences);
  component = mount(RunRetention, {
    target: document.body.appendChild(document.createElement("div")),
  });
  flushSync();
  await settle();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

const field = () =>
  document.querySelector<HTMLInputElement>("[name=preference-run-keep-days]")!;
const question = () =>
  document.querySelector<HTMLElement>("[data-run-retention-question]");
const saved = () =>
  shell
    .called("preferences_save")
    .map(
      (call) => (call.args.preferences as { runKeepDays: number }).runKeepDays,
    );

async function type(value: string) {
  field().value = value;
  field().dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
  await settle();
}

async function click(marker: string) {
  document.querySelector<HTMLElement>(`[${marker}]`)!.click();
  flushSync();
  await settle();
}

test("nothing is deleted as it starts", () => {
  expect(field().value).toBe("0");
  expect(question()).toBeNull();
});

test("a number of days that deletes nothing now is saved at once", async () => {
  await type("30");
  expect(shell.called("job_runs_older_than")[0].args).toEqual({ days: 30 });
  expect(question()).toBeNull();
  expect(saved()).toEqual([30]);
});

test("one that deletes runs now is saved only after the yes", async () => {
  old = 12;
  await type("3");
  expect(question()?.textContent).toContain("12 runs");
  expect(question()?.textContent).toContain("3 days");
  expect(saved()).toEqual([]);
  await click("data-run-retention-confirm");
  expect(saved()).toEqual([3]);
  expect(question()).toBeNull();
});

test("Cancel changes nothing", async () => {
  old = 1;
  await type("3");
  expect(question()?.textContent).toContain("1 run now");
  await click("data-run-retention-cancel");
  expect(question()).toBeNull();
  expect(field().value).toBe("0");
  expect(saved()).toEqual([]);
});

test("0 and an empty field turn it off without a question", async () => {
  old = 5;
  preferences.current.runKeepDays = 30;
  flushSync();
  await type("");
  expect(shell.called("job_runs_older_than")).toEqual([]);
  expect(saved()).toEqual([0]);
});

test("what is no number of days is not taken", async () => {
  preferences.current.runKeepDays = 30;
  flushSync();
  await type("-3");
  expect(field().value).toBe("30");
  await type("1.5");
  expect(field().value).toBe("30");
  expect(saved()).toEqual([]);
});
