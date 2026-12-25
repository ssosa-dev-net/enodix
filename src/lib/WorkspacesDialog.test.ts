// The list of workspaces to switch to: each folder is looked for first, which
// takes its time for one on a server that does not answer (#494).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import WorkspacesDialog from "./WorkspacesDialog.svelte";
import { fakeShell, pending, settle, type Pending } from "../test/shell";

let dialog: ReturnType<typeof mount> | null = null;
let listed: Pending<unknown>;
let onopen: ReturnType<typeof vi.fn<(path: string) => Promise<null>>>;

const LIST = [
  { name: "lab", path: "C:/ws/lab", open: true, available: true },
  { name: "branch", path: "C:/ws/branch", open: false, available: true },
  { name: "core", path: "C:/ws/core", open: false, available: true },
];

beforeEach(async () => {
  listed = pending<unknown>();
  onopen = vi.fn(async () => null);
  fakeShell().answer("workspaces_list", () => listed.promise);
  dialog = mount(WorkspacesDialog, {
    target: document.body,
    props: { onswitch: async () => null, onopen, onclose: () => {} },
  });
  await settle();
});

afterEach(() => {
  if (dialog) void unmount(dialog);
  dialog = null;
  document.body.innerHTML = "";
});

const box = () =>
  document.querySelector<HTMLInputElement>("[name=workspace-query]")!;
const said = () => document.querySelector(".empty")?.textContent;

async function enter() {
  box().dispatchEvent(
    new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
  );
  await settle();
}

test("says that it looks for the folders, then offers the one after the open one", async () => {
  expect(said()).toBe("Looking for the folders…");
  // Nothing to switch to yet.
  await enter();
  expect(onopen).not.toHaveBeenCalled();

  listed.resolve(LIST);
  await settle();
  expect(said()).toBeUndefined();
  await enter();
  expect(onopen).toHaveBeenCalledWith("C:/ws/branch");
});

test("what was typed meanwhile finds its first match", async () => {
  box().value = "co";
  box().dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
  listed.resolve(LIST);
  await settle();
  await enter();
  expect(onopen).toHaveBeenCalledWith("C:/ws/core");
});

test("says so when there is none, and why it could not look", async () => {
  listed.reject("the list cannot be read");
  await settle();
  expect(said()).toBe("No workspace yet: create one or add a folder.");
  expect(document.querySelector("[data-workspace-error]")?.textContent).toBe(
    "the list cannot be read",
  );
});
