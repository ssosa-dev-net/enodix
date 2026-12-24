// Synchronise… (#165): the dialog shows what the core found before
// anything moves; the copy and the deletion have a yes each, and deletion
// is not said yes to by default.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import SyncDialog from "./SyncDialog.svelte";
import type { SyncPlan } from "./files";
import { fakeShell, settle, type FakeShell } from "../test/shell";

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

const plan = (over: Partial<SyncPlan> = {}): SyncPlan => ({
  id: 7,
  mode: "up",
  delete: false,
  local: "C:\work\cfg",
  remote: "/cfg",
  up: [{ path: "new.txt", size: 9, reason: "new" }],
  upCount: 1,
  upBytes: 9,
  down: [],
  downCount: 0,
  downBytes: 0,
  foldersUp: 0,
  foldersDown: 0,
  deletes: [],
  deleteCount: 0,
  deleteBytes: 0,
  same: 3,
  targetNewer: 0,
  extra: 0,
  skipped: [],
  skippedCount: 0,
  notEnoughSpace: null,
  clockWarning: null,
  ...over,
});

async function show(answer: SyncPlan) {
  shell.answer("files_plan_sync", () => answer);
  const onstart = vi.fn();
  const onclose = vi.fn();
  shown = mount(SyncDialog, {
    target,
    props: {
      id: 1,
      folder: "/cfg",
      name: "r1",
      production: false,
      choose: async () => "C:\work\cfg",
      onstart,
      onclose,
    },
  });
  flushSync();
  await settle();
  return { onstart, onclose };
}

const button = (action: string) =>
  target.querySelector<HTMLButtonElement>(
    `[data-files-sync-action="${action}"]`,
  )!;

test("the differences are listed and the copy starts without deleting", async () => {
  const { onstart } = await show(plan());
  expect(
    target.querySelector("[data-files-sync-summary]")?.textContent,
  ).toMatch(/To the device: 1 file \(9 B\)/);
  expect(target.querySelector("[data-files-sync-item]")?.textContent).toContain(
    "new.txt",
  );
  expect(target.querySelector("[data-files-sync-deletes]")).toBeNull();
  expect(shell.called("files_plan_sync")[0].args).toMatchObject({
    mode: "up",
    delete: false,
    local: "C:\work\cfg",
  });
  button("confirm").click();
  expect(onstart).toHaveBeenCalledWith(
    expect.objectContaining({ id: 7 }),
    false,
    false,
    false,
  );
});

test("deletions have a yes of their own, unticked by default", async () => {
  const withDeletes = plan({
    delete: true,
    deletes: [{ path: "old.txt", side: "remote", folder: false, size: 4 }],
    deleteCount: 1,
    deleteBytes: 4,
  });
  const { onstart } = await show(withDeletes);
  expect(
    target.querySelector("[data-files-sync-delete]")?.textContent,
  ).toContain("old.txt");
  expect(button("confirm").textContent).toBe("Copy");
  button("confirm").click();
  expect(onstart).toHaveBeenLastCalledWith(
    expect.anything(),
    false,
    false,
    false,
  );
});

test("ticking the deletion's yes says so on the button and in the call", async () => {
  const withDeletes = plan({
    delete: true,
    deletes: [{ path: "old.txt", side: "remote", folder: false, size: 4 }],
    deleteCount: 1,
    deleteBytes: 4,
  });
  const { onstart } = await show(withDeletes);
  const yes = target.querySelector<HTMLInputElement>(
    "[data-files-sync-yes-delete]",
  )!;
  yes.click();
  flushSync();
  expect(button("confirm").textContent).toBe("Copy and delete");
  button("confirm").click();
  expect(onstart).toHaveBeenLastCalledWith(
    expect.anything(),
    false,
    true,
    false,
  );
});

test("cancel drops the plan in the core and starts nothing", async () => {
  const { onstart, onclose } = await show(plan());
  button("cancel").click();
  expect(onclose).toHaveBeenCalled();
  expect(onstart).not.toHaveBeenCalled();
  unmount(shown!);
  shown = null;
  await settle();
  expect(shell.called("files_discard_plan")[0].args).toEqual({ plan: 7 });
});

test("two folders that are the same leave nothing to confirm", async () => {
  await show(plan({ up: [], upCount: 0, upBytes: 0 }));
  expect(button("confirm").disabled).toBe(true);
  expect(
    target.querySelector("[data-files-sync-summary]")?.textContent,
  ).toContain("the same");
});

test("files that replace a newer file have their own count and list", async () => {
  await show(
    plan({
      up: [
        { path: "a.txt", size: 3, reason: "size" },
        { path: "b.txt", size: 5, reason: "targetNewer" },
      ],
      upCount: 2,
      upBytes: 8,
      targetNewer: 1,
    }),
  );
  expect(
    target.querySelector("[data-files-sync-target-newer]")?.textContent,
  ).toContain("1 file will replace a newer file");
  const own = target.querySelectorAll(
    '[data-files-sync-list="target-newer"] [data-files-sync-item]',
  );
  expect([...own].map((li) => li.getAttribute("data-files-sync-item"))).toEqual(
    ["b.txt"],
  );
});

test("a file sent again after a failed checksum says why (#522)", async () => {
  await show(plan({ up: [{ path: "a.bin", size: 3, reason: "failedCheck" }] }));
  expect(
    target.querySelector('[data-files-sync-item="a.bin"]')?.textContent,
  ).toContain("its last upload failed its checksum");
});

test("every item of a list is shown, not the first few", async () => {
  const up = Array.from({ length: 30 }, (_, at) => ({
    path: `f${at}.txt`,
    size: 1,
    reason: "new" as const,
  }));
  await show(plan({ up, upCount: 30, upBytes: 30 }));
  expect(
    target.querySelectorAll(
      '[data-files-sync-list="up"] [data-files-sync-item]',
    ),
  ).toHaveLength(30);
});

test("both ways warns about the device's clock", async () => {
  shell.answer("files_plan_sync", () => plan({ mode: "both" }));
  await show(plan({ mode: "both" }));
  target
    .querySelector<HTMLInputElement>('[data-files-sync-mode="both"]')!
    .click();
  flushSync();
  await settle();
  expect(target.querySelector("[data-files-sync-clocks]")).not.toBeNull();
});

test("a warning about the clocks is shown above the lists and needs its own yes", async () => {
  const warned = plan({
    mode: "both",
    clockWarning:
      "The device has file times before 2000: its clock looks unset.",
  });
  shell.answer("files_plan_sync", () => warned);
  const { onstart } = await show(warned);
  const warning = target.querySelector("[data-files-sync-clock-warning]");
  expect(warning?.textContent).toContain("before 2000");
  // Above the lists.
  const summary = target.querySelector("[data-files-sync-summary]")!;
  expect(
    warning!.compareDocumentPosition(summary) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(button("confirm").disabled).toBe(true);
  button("confirm").click();
  expect(onstart).not.toHaveBeenCalled();

  target
    .querySelector<HTMLInputElement>("[data-files-sync-yes-clocks]")!
    .click();
  flushSync();
  expect(button("confirm").disabled).toBe(false);
  button("confirm").click();
  expect(onstart).toHaveBeenLastCalledWith(
    expect.anything(),
    false,
    false,
    true,
  );
});
