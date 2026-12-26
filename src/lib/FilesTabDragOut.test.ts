// Files dragged out of the Files tab (#167): when a press on a name is a drag,
// what the shell is told to drag, and what the tab does once it is dropped.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import type { DragEnd, DragNews } from "./dragOut";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent> | null = null;
let end: DragEnd;

const entry = (name: string, kind: string, size = 10) => ({
  name,
  kind,
  size,
  modified: 1_700_000_000,
  permissions: null,
});

beforeEach(() => {
  shell = fakeShell();
  end = { kind: "nowhere" };
  shell.answer("files_open", (args) => {
    events = args.onEvent as Channel<BrowserEvent>;
    return 1;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("files_parallel", () => 3);
  shell.answer("files_can_drag_out", () => true);
  shell.answer("files_drag_out", () => end);
  shell.answer("files_existing_locally", () => []);
  shell.answer("files_download", () => []);
  profiles.vault = "unlocked";
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

async function show() {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  events!.onmessage({
    kind: "connected",
    notice: null,
    listing: {
      folder: "/flash",
      parent: "/",
      entries: [
        entry("logs", "folder"),
        entry("a.bin", "file"),
        entry("b.bin", "file", 20),
        entry("c.bin", "file", 30),
        entry("latest", "link"),
      ],
    },
    kept: false,
  } as BrowserEvent);
  await settle();
  flushSync();
}

function mouse(on: EventTarget, type: string, x: number, buttons = 1) {
  const init = { bubbles: true, button: 0, buttons, clientX: x, clientY: 5 };
  on.dispatchEvent(new MouseEvent(type, init));
}

const nameOf = (name: string) =>
  target.querySelector(`[data-files-entry="${name}"] td.name`)!
    .firstElementChild!;

/** Presses `name` and moves the pointer `far` from there. */
async function pull(name: string, far = 40) {
  mouse(nameOf(name), "mousedown", 5);
  mouse(window, "mousemove", 5 + far);
  await settle();
  flushSync();
}

const dragged = () =>
  shell.called("files_drag_out").map((call) => call.args.what);

const file = (name: string, size = 10) => ({
  name,
  size,
  modified: 1_700_000_000,
});

test("a name that is pulled is dragged; a press or a small move is not", async () => {
  await show();
  await pull("a.bin", 3);
  mouse(window, "mouseup", 8, 0);
  mouse(window, "mousemove", 90, 0);
  await settle();
  expect(dragged()).toEqual([]);

  await pull("a.bin");
  expect(dragged()).toEqual([{ kind: "files", files: [file("a.bin")] }]);
  expect(shell.called("files_drag_out")[0]!.args.folder).toBe("/flash");
  // Given up: nothing is fetched.
  expect(shell.called("files_download")).toEqual([]);
});

test("a ticked file takes the other ticked ones along, another file goes alone", async () => {
  await show();
  for (const name of ["a.bin", "b.bin"])
    target
      .querySelector<HTMLInputElement>(`[data-files-select="${name}"]`)!
      .click();
  flushSync();
  await pull("b.bin");
  await pull("c.bin");
  expect(dragged()).toEqual([
    { kind: "files", files: [file("a.bin"), file("b.bin", 20)] },
    { kind: "files", files: [file("c.bin", 30)] },
  ]);
});

test("dropped in a folder, the files are downloaded there, once a file in the way may go", async () => {
  await show();
  end = { kind: "into", folder: "/home/me/Desktop" };
  await pull("a.bin");
  const downloads = () => shell.called("files_download").map((c) => c.args);
  expect(downloads()).toHaveLength(1);
  expect(downloads()[0]).toMatchObject({
    names: ["a.bin"],
    into: "/home/me/Desktop",
  });

  shell.answer("files_existing_locally", () => ["b.bin"]);
  await pull("b.bin");
  expect(downloads()).toHaveLength(1);
  expect(target.textContent).toContain("Replace");
});

test("a folder is dragged and not opened; dropped in a folder, its plan is asked about", async () => {
  await show();
  end = { kind: "into", folder: "/home/me/Desktop" };
  shell.answer("files_plan_download_folder", () => {
    throw "the plan was asked for";
  });
  await pull("logs");
  nameOf("logs").dispatchEvent(
    new MouseEvent("click", { bubbles: true, detail: 1 }),
  );
  await settle();
  expect(dragged()).toEqual([{ kind: "folder", name: "logs" }]);
  expect(shell.called("files_list")).toEqual([]);
  expect(shell.called("files_plan_download_folder")).toHaveLength(1);
});

test("files another program takes are listed, and a failure is said", async () => {
  await show();
  end = { kind: "handed" };
  await pull("a.bin");
  const news = shell.called("files_drag_out")[0]!.args
    .onNews as Channel<DragNews>;
  news.onmessage({
    kind: "files",
    added: [
      {
        id: 7,
        name: "a.bin",
        direction: "download",
        local: "/private/a.bin",
        remote: "/flash/a.bin",
      },
    ],
  } as unknown as DragNews);
  await settle();
  flushSync();
  expect(target.querySelectorAll("[data-transfer]")).toHaveLength(1);
  // Where it is on its way is the app's own folder: not said.
  expect(target.textContent).not.toContain("/private");
  news.onmessage({ kind: "failed", reason: "the disk is full" });
  await settle();
  flushSync();
  expect(target.textContent).toContain("Not fetched: the disk is full");
});

test("a link is no drag, and nothing is where the desktop cannot take files", async () => {
  await show();
  await pull("latest");
  expect(dragged()).toEqual([]);
  unmount(shown!);
  shell.answer("files_can_drag_out", () => false);
  await show();
  await pull("a.bin");
  expect(dragged()).toEqual([]);
  expect(target.querySelector("[data-files-drag-out]")).toBeNull();
});

test("a press on a name that can be dragged selects no text; elsewhere it does", async () => {
  await show();
  const press = (on: Element) => {
    const init = { bubbles: true, cancelable: true, button: 0 };
    const held = !on.dispatchEvent(new MouseEvent("mousedown", init));
    mouse(window, "mouseup", 0, 0);
    return held;
  };
  expect(press(nameOf("a.bin"))).toBe(true);
  expect(press(nameOf("logs"))).toBe(true);
  expect(press(nameOf("latest"))).toBe(false);
  expect(
    press(target.querySelector('[data-files-entry="a.bin"] td.number')!),
  ).toBe(false);
});

const newsOf = (call: number) =>
  shell.called("files_drag_out")[call]!.args.onNews as Channel<DragNews>;

const row = () =>
  target.querySelector("[data-files-folder-summary]") as HTMLElement | null;

const STARTED = {
  run: 9,
  added: [
    {
      id: 7,
      name: "logs/a.log",
      direction: "download",
      local: "/private/a.log",
      remote: "/flash/logs/a.log",
    },
  ],
  failures: [],
  failureCount: 0,
};

test("a folder another program takes has its row from the drop on, and no other folder goes meanwhile", async () => {
  await show();
  end = { kind: "handed" };
  shell.answer("files_folder_summary", () => ({
    done: 1,
    bytes: 3,
    failed: [],
    failedCount: 0,
    cancelled: 0,
    skipped: [],
    skippedCount: 0,
    renamed: [],
    renamedCount: 0,
    deleted: 0,
    deletesHeld: null,
  }));
  await pull("logs");
  expect(row()?.dataset.filesFolderSummary).toBe("running");
  expect(row()?.textContent).toContain("reading");
  await pull("logs");
  expect(dragged()).toHaveLength(1);
  newsOf(0).onmessage({
    kind: "folder",
    name: "logs",
    started: STARTED,
  } as unknown as DragNews);
  await settle();
  flushSync();
  expect(row()?.dataset.filesFolderSummary).toBe("done");
  expect(row()?.textContent).toContain("1 file done");
});

test("news that comes before the drag has ended leaves no row behind", async () => {
  await show();
  for (const [news, how, words] of [
    [{ kind: "failed", reason: "no such folder" }, "handed", "no such folder"],
    [{ kind: "unused" }, "handed", "did not ask for the files"],
    [{ kind: "unused" }, "nowhere", null],
  ] as [DragNews, "handed" | "nowhere", string | null][]) {
    shell.answer("files_drag_out", (args) => {
      (args.onNews as Channel<DragNews>).onmessage(news);
      return { kind: how };
    });
    await pull("logs");
    expect(row()).toBeNull();
    if (words) expect(target.textContent).toContain(words);
    else expect(target.textContent).not.toContain("Not fetched");
  }
});

test("Cancel stops a folder that has no run yet", async () => {
  await show();
  end = { kind: "handed" };
  shell.answer("files_stop_drag_out", () => true);
  await pull("logs");
  const cancel = target.querySelector<HTMLButtonElement>(
    '[data-files-folder-action="cancel"]',
  )!;
  // A file that fails meanwhile is another drag.
  await pull("a.bin");
  newsOf(1).onmessage({ kind: "failed", reason: "the disk is full" });
  await settle();
  flushSync();
  expect(cancel.disabled).toBe(false);
  cancel.click();
  expect(shell.called("files_stop_drag_out")[0]!.args.id).toBe(1);
  newsOf(0).onmessage({ kind: "failed", reason: "it was cancelled" });
  await settle();
  flushSync();
  expect(row()).toBeNull();
  expect(target.textContent).toContain("it was cancelled");
});

test("a folder stopped on its way says why", async () => {
  await show();
  end = { kind: "handed" };
  shell.answer("files_folder_summary", () => new Promise(() => {}));
  await pull("logs");
  newsOf(0).onmessage({
    kind: "folder",
    name: "logs",
    started: STARTED,
  } as unknown as DragNews);
  await settle();
  newsOf(0).onmessage({ kind: "failed", reason: "that took too long" });
  await settle();
  flushSync();
  expect(row()).not.toBeNull();
  expect(target.textContent).toContain("Not fetched: that took too long");
});

test("a folder that fails, or that nobody reads, takes its row away and says why", async () => {
  await show();
  end = { kind: "handed" };
  const told: [DragNews, string][] = [
    [{ kind: "failed", reason: "no such folder" }, "no such folder"],
    [{ kind: "unused" }, "did not ask for the files"],
  ];
  for (const [at, [news, words]] of told.entries()) {
    await pull("logs");
    expect(row()).not.toBeNull();
    newsOf(at).onmessage(news);
    await settle();
    flushSync();
    expect(row()).toBeNull();
    expect(target.textContent).toContain(words);
  }
});
