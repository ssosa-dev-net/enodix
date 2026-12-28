// A workspace identifier seen at a new folder (#93): a card says whose
// profiles they are and asks; "Use them here" approves the folder, "Not now"
// leaves its hosts asking for the login. An approved folder shows nothing.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import FolderApprovalNotice from "./FolderApprovalNotice.svelte";
import { reactiveProps } from "../test/reactive.svelte";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
import { rootAt } from "../test/workspace";

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

const card = () => target.querySelector("[data-folder-approval]");

async function show(access: unknown) {
  shell.answer("workspace_folder_access", () => access);
  const onapproved = vi.fn();
  shown = mount(FolderApprovalNotice, {
    target,
    props: { root: rootAt("D:\\copy"), revision: 1, onapproved },
  });
  flushSync();
  await settle();
  return onapproved;
}

const unapproved = {
  kind: "unapproved",
  id: "3f2b8c4e",
  approved: ["C:\\work\\lab"],
};

test("an approved folder shows nothing", async () => {
  await show({ kind: "approved" });
  expect(card()).toBeNull();
});

test("a folder not approved for its identifier asks, and the yes approves it", async () => {
  const onapproved = await show(unapproved);
  expect(card()?.textContent).toContain("3f2b8c4e");
  expect(
    target.querySelector("[data-folder-approval-folders]")?.textContent,
  ).toBe("C:\\work\\lab");

  target
    .querySelector<HTMLButtonElement>(
      '[data-folder-approval-action="approve"]',
    )!
    .click();
  await settle();
  // For the identifier on the card, whatever the workspace has by now.
  expect(shell.called("workspace_folder_approve")).toEqual([
    expect.objectContaining({
      args: expect.objectContaining({ id: "3f2b8c4e" }),
    }),
  ]);
  expect(onapproved).toHaveBeenCalledOnce();
  expect(card()).toBeNull();
});

test("Not now approves nothing", async () => {
  await show(unapproved);
  target
    .querySelector<HTMLButtonElement>(
      '[data-folder-approval-action="dismiss"]',
    )!
    .click();
  flushSync();
  expect(card()).toBeNull();
  expect(shell.called("workspace_folder_approve")).toHaveLength(0);
});

test("an unreadable file of approved folders says so, and still asks", async () => {
  await show({ kind: "unapproved", id: "3f2b8c4e", approved: [] });
  expect(
    target.querySelector("[data-folder-approval-unreadable]")?.textContent,
  ).toContain("login-places.json");
  expect(target.querySelector("[data-folder-approval-folders]")).toBeNull();
});

// The file that keeps the approvals can be slow to read (#494).
test("an answer asked for before the yes, or before a later one, is not shown", async () => {
  const asks: Pending<unknown>[] = [];
  shell.answer("workspace_folder_access", () => {
    const asked = pending<unknown>();
    asks.push(asked);
    return asked.promise;
  });
  const props = reactiveProps({
    root: rootAt("D:\\copy"),
    revision: 1,
    onapproved: () => {},
  });
  shown = mount(FolderApprovalNotice, { target, props });
  flushSync();
  props.revision = 2;
  flushSync();
  asks[1]!.resolve(unapproved);
  await settle();
  asks[0]!.resolve({ kind: "approved" });
  await settle();
  expect(card()).not.toBeNull();

  props.revision = 3;
  flushSync();
  target
    .querySelector<HTMLButtonElement>(
      '[data-folder-approval-action="approve"]',
    )!
    .click();
  await settle();
  expect(card()).toBeNull();
  asks[2]!.resolve(unapproved);
  await settle();
  expect(card()).toBeNull();
});
