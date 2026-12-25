// The platform editor's save (#212): what it says about the approval on
// this computer, which the core decides.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { approvalChanges } from "./approvals.svelte";
import { inventory } from "./inventory.svelte";
import { unsavedForms } from "./leftBehind.svelte";
import Platforms from "./Platforms.svelte";
import type { SavedPlatform, WorkspaceView } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

const MINE = {
  definition: {
    name: "mine",
    otherNames: ["ours"],
    prompt: "[>#]",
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
    fileFolder: null,
    guardedCommands: null,
  },
  source: "workspace",
  error: null,
};
/** A built-in one no real device was tried with (#86). */
const UNTRIED = {
  definition: { ...MINE.definition, name: "nxos", otherNames: [] },
  source: "builtIn",
  error: null,
  unverified: true,
};

// jsdom lays nothing out: what is scrolled to is told by the calls.
const scrolled = vi.fn<(this: Element) => void>();
Element.prototype.scrollIntoView = scrolled;

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let answer: () => SavedPlatform;

beforeEach(async () => {
  document.body.innerHTML = "";
  scrolled.mockClear();
  const workspace = {
    root: "/w",
    platforms: [MINE, UNTRIED],
  } as unknown as WorkspaceView;
  inventory.workspace = workspace;
  shell = fakeShell();
  shell.answer("platform_save", () => ({ workspace, result: answer() }));
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(Platforms, { target, props: { onclose: () => {} } });
  flushSync();
  await settle();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
});

const saved = () =>
  document.querySelector<HTMLElement>("[data-platform-saved]");
const said = () => saved()?.textContent?.replace(/\s+/g, " ").trim();
const press = async (action: string) => {
  document
    .querySelector<HTMLButtonElement>(`[data-platform-action=${action}]`)!
    .click();
  await settle();
};
async function editAndSave() {
  await press("edit");
  const paging = document.querySelector<HTMLInputElement>(
    "[name=platform-disable-paging]",
  )!;
  paging.value = "terminal length 1";
  paging.dispatchEvent(new Event("input", { bubbles: true }));
  await press("save");
}

test("a save that approved says so, and the list of approvals is read again", async () => {
  answer = () => ({ approval: "approved" });
  const before = approvalChanges.count;
  await editAndSave();
  expect(saved()?.dataset.platformSaved).toBe("approved");
  expect(said()).toContain("mine is saved, and approved on this computer");
  expect(approvalChanges.count).toBe(before + 1);
  // What was on screen is what is sent, whole.
  expect(shell.called("platform_save")[0].args).toMatchObject({
    opened: MINE.definition,
    definition: {
      name: "mine",
      otherNames: ["ours"],
      prompt: "[>#]",
      disablePaging: "terminal length 1",
    },
  });
});

test("a save that did not approve says why, and that pre-flight asks", async () => {
  answer = () => ({
    approval: "notApproved",
    reason: "the version it replaces was not approved here",
  });
  await editAndSave();
  expect(saved()?.dataset.platformSaved).toBe("notApproved");
  expect(said()).toBe(
    "mine is saved, but not approved on this computer: the version it replaces was not approved here. The next job that uses it shows all of it at pre-flight and asks.",
  );
  // It is about the last save only.
  await press("edit");
  expect(saved()).toBeNull();
});

test("a definition saved as built in needs no approval", async () => {
  answer = () => ({ approval: "builtIn" });
  await editAndSave();
  expect(said()).toContain("which needs no approval");
});

test("a refused save says why and nothing about an approval", async () => {
  answer = () => {
    throw "the platform mine cannot be saved";
  };
  await editAndSave();
  expect(saved()).toBeNull();
  expect(
    document.querySelector("[data-platform-error-message]")?.textContent,
  ).toContain("cannot be saved");
  expect(document.querySelector("[data-platform-form]")).not.toBeNull();
  // Save is at the foot of a form longer than the window.
  expect(scrolled.mock.contexts).toEqual([
    document.querySelector("[data-platform-error-message]"),
  ]);
});

/** A live reload lists `definition` under the open form. */
async function reload(definition: object | null) {
  inventory.workspace = {
    root: "/w",
    platforms: definition ? [{ ...MINE, definition }] : [],
  } as unknown as WorkspaceView;
  await settle();
}
const field = (name: string) =>
  document.querySelector<HTMLInputElement>(`[name=platform-${name}]`)!;
async function type(name: string, value: string) {
  field(name).value = value;
  field(name).dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
}
const question = () => document.querySelector("[data-changed-on-disk]");
const keep = async (which: "mine" | "theirs") => {
  document
    .querySelector<HTMLButtonElement>(`[data-changed-keep=${which}]`)!
    .click();
  await settle();
};
const PULLED = { ...MINE.definition, showConfig: "show version" };

test("a definition that changes on disk asks, and the save says both what the form was filled from and what it is over", async () => {
  answer = () => ({ approval: "approved" });
  await press("edit");
  await type("disable-paging", "terminal length 1");
  await reload(PULLED);
  expect(question()?.textContent).toContain("Show config");
  expect(question()?.textContent).toContain("show version");
  // Only what differs.
  expect(question()?.textContent).not.toContain("Prompt");
  await keep("mine");
  expect(question()).toBeNull();
  await press("save");
  expect(shell.called("platform_save")[0].args).toEqual({
    workspace: "/w",
    opened: MINE.definition,
    shown: PULLED,
    definition: expect.objectContaining({
      disablePaging: "terminal length 1",
      showConfig: null,
    }),
  });
});

test("a definition that changes on disk while nothing is edited shows as it is now", async () => {
  answer = () => ({ approval: "approved" });
  await press("edit");
  await reload(PULLED);
  expect(question()).toBeNull();
  expect(field("show-config").value).toBe("show version");
  await press("save");
  expect(shell.called("platform_save")[0].args).toMatchObject({
    opened: PULLED,
    shown: PULLED,
  });
});

test("a save refused because the definition changed shows theirs, to take", async () => {
  answer = () => {
    throw { changedOnDisk: { why: "it changed", now: PULLED } };
  };
  await editAndSave();
  expect(document.querySelector("[data-platform-error-message]")).toBeNull();
  expect(scrolled.mock.contexts).toEqual([question()]);
  await keep("theirs");
  expect(field("show-config").value).toBe("show version");
  expect(field("disable-paging").value).toBe("terminal length 0");
  // The next form does not ask about it.
  await press("cancel");
  await press("edit");
  expect(question()).toBeNull();
});

test("a definition removed on disk is saved as a new one, or dropped", async () => {
  answer = () => ({ approval: "approved" });
  await press("edit");
  await reload(null);
  expect(question()?.textContent).toContain("no longer on disk");
  await keep("mine");
  await press("save");
  expect(shell.called("platform_save")[0].args).toMatchObject({
    opened: MINE.definition,
    shown: null,
  });

  await reload(MINE.definition);
  await press("edit");
  await reload(null);
  await keep("theirs");
  expect(document.querySelector("[data-platform-form]")).toBeNull();
});

test("the form has the keyboard as it opens", async () => {
  await press("new");
  expect(document.activeElement).toBe(field("name"));
  await press("cancel");

  // The name of a built-in platform stays.
  inventory.workspace = {
    root: "/w",
    platforms: [{ ...MINE, source: "builtIn" }],
  } as unknown as WorkspaceView;
  await settle();
  await press("edit");
  expect(document.activeElement).toBe(field("other-names"));
});

test("a form is unsaved once something in it was changed", async () => {
  for (const [open, named] of [
    ["new", "the form for a new platform"],
    ["edit", "the form for the platform mine"],
  ]) {
    await press(open);
    expect(unsavedForms()).toEqual([]);
    field("prompt").value = "[$]";
    field("prompt").dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect(unsavedForms()).toEqual([named]);
    await press("cancel");
    expect(unsavedForms()).toEqual([]);
  }
});

test("a platform tried on no real device says so in the list", () => {
  const said = (name: string) =>
    document.querySelector(
      `[data-platform="${name}"] [data-platform-unverified]`,
    )?.textContent;
  expect(said("nxos")).toBe("not verified on a real device");
  expect(said("mine")).toBeUndefined();
});
