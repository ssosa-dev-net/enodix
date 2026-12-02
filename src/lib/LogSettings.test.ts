// The Preferences view's session log section (#151): the folder and the
// file name template are per computer; a folder the open workspace suggests
// is offered with a question and used only after the user's yes; a
// template the core refuses says why and is not saved.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import LogSettingsSection from "./LogSettings.svelte";
import type { LogSettings } from "./logs";
import { preferences } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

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
