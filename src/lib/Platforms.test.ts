// The platform editor's save (#212): what it says about the approval on
// this computer, which the core decides.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { approvalChanges } from "./approvals.svelte";
import { inventory } from "./inventory.svelte";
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

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let answer: () => SavedPlatform;

beforeEach(async () => {
  document.body.innerHTML = "";
  const workspace = {
    root: "/w",
    platforms: [MINE],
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
});

test("the save says what the form was opened on, whatever is listed by then", async () => {
  answer = () => ({ approval: "approved" });
  await press("edit");
  // A live reload lists another version under the open form.
  inventory.workspace = {
    root: "/w",
    platforms: [
      { ...MINE, definition: { ...MINE.definition, disablePaging: null } },
    ],
  } as unknown as WorkspaceView;
  await settle();
  await press("save");
  expect(shell.called("platform_save")[0].args).toEqual({
    workspace: "/w",
    opened: MINE.definition,
    definition: expect.objectContaining({ disablePaging: "terminal length 0" }),
  });
});
