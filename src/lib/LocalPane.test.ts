// The Files tab's local pane (#167, part 2): a folder of this computer
// beside the device's, uploads from it and downloads into it through the
// tab's own transfers and their questions.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, LocalListing } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

const HOME: LocalListing = {
  folder: "C:\\Users\\me",
  parent: "C:\\Users",
  unnamed: 0,
  unreadable: 0,
  cut: 0,
  entries: [
    {
      name: "backups",
      path: "C:\\Users\\me\\backups",
      kind: "folder",
      size: null,
      modified: 1,
    },
    {
      name: "a.cfg",
      path: "C:\\Users\\me\\a.cfg",
      kind: "file",
      size: 11,
      modified: 1,
    },
    {
      name: "b.bin",
      path: "C:\\Users\\me\\b.bin",
      kind: "file",
      size: 2048,
      modified: 1,
    },
  ],
};

const BACKUPS: LocalListing = {
  folder: "C:\\Users\\me\\backups",
  parent: "C:\\Users\\me",
  unnamed: 0,
  unreadable: 0,
  cut: 0,
  entries: [],
};

beforeEach(() => {
  shell = fakeShell();
  events = [];
  shell.answer("files_open", (args) => {
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("files_list_local", (args) =>
    args.path === "C:\\Users\\me\\backups" ? BACKUPS : HOME,
  );
  shell.answer("files_local_roots", () => ["C:\\", "D:\\"]);
  shell.answer("files_present", () => []);
  shell.answer("files_existing_locally", () => []);
  shell.answer("files_upload", () => []);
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

async function connect() {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  events[0]!.onmessage({
    kind: "connected",
    kept: false,
    notice: null,
    listing: {
      folder: "/flash",
      parent: "/",
      entries: [
        {
          name: "running.cfg",
          kind: "file",
          size: 5,
          modified: 1,
          permissions: "rw-r--r--",
        },
      ],
    },
  });
  await settle();
  flushSync();
}

const click = async (selector: string) => {
  target.querySelector<HTMLElement>(selector)!.click();
  await settle();
  flushSync();
};

const tick = async (selector: string) => {
  target.querySelector<HTMLInputElement>(selector)!.click();
  await settle();
  flushSync();
};

test("the pane is off until asked for, then lists the home folder beside the device's", async () => {
  await connect();
  expect(target.querySelector("[data-local-pane]")).toBeNull();
  expect(shell.called("files_list_local")).toHaveLength(0);

  await click("[data-files-action=local-pane]");
  expect(
    target
      .querySelector("[data-files-panes]")!
      .getAttribute("data-files-panes"),
  ).toBe("two");
  // Asked with no folder: the shell starts in the home folder.
  expect(shell.called("files_list_local")[0]!.args).toEqual({
    folder: null,
    path: "",
  });
  const pane = target.querySelector("[data-local-pane]")!;
  expect(pane.getAttribute("data-local-folder")).toBe("C:\\Users\\me");
  expect(
    [...pane.querySelectorAll("[data-local-entry]")].map((row) =>
      row.getAttribute("data-local-entry"),
    ),
  ).toEqual(["backups", "a.cfg", "b.bin"]);
  // The device's listing is still there.
  expect(
    target.querySelector("[data-files-entry='running.cfg']"),
  ).not.toBeNull();
  expect(target.querySelector("[data-local-root]")).not.toBeNull();

  await click("[data-files-action=local-pane]");
  expect(target.querySelector("[data-local-pane]")).toBeNull();
});

test("opening a folder lists it from the folder shown; up goes to the parent", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  await click("[data-local-open=backups]");
  expect(shell.called("files_list_local")[1]!.args).toEqual({
    folder: "C:\\Users\\me",
    path: "C:\\Users\\me\\backups",
  });
  expect(
    target
      .querySelector("[data-local-pane]")!
      .getAttribute("data-local-folder"),
  ).toBe("C:\\Users\\me\\backups");
  expect(target.querySelector("[data-local-empty]")).not.toBeNull();
  await click("[data-local-action=up]");
  expect(shell.called("files_list_local")[2]!.args.path).toBe("C:\\Users\\me");
});

test("a failed listing says why and keeps the folder shown", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  shell.answer("files_list_local", () => {
    throw "C:\\nowhere does not exist";
  });
  await click("[data-local-action=refresh]");
  expect(target.querySelector("[data-local-error]")!.textContent).toContain(
    "does not exist",
  );
  expect(
    target
      .querySelector("[data-local-pane]")!
      .getAttribute("data-local-folder"),
  ).toBe("C:\\Users\\me");
});

test("ticked local files upload into the device's folder, asking over names already there", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  expect(
    target
      .querySelector<HTMLButtonElement>("[data-local-action=upload]")!
      .hasAttribute("disabled"),
  ).toBe(true);
  await tick("[data-local-select='a.cfg']");
  await tick("[data-local-select='b.bin']");
  shell.answer("files_present", () => ["a.cfg"]);
  await click("[data-local-action=upload]");

  // Nothing is sent before the answer: the same question as an upload.
  expect(shell.called("files_present")[0]!.args).toMatchObject({
    folder: "/flash",
    names: ["a.cfg", "b.bin"],
  });
  expect(shell.called("files_upload")).toHaveLength(0);
  const question = target.querySelector("[data-files-transfer-confirm]");
  expect(question).not.toBeNull();
  expect(question!.textContent).toContain("a.cfg");
  await click("[data-files-transfer-action=confirm]");
  expect(shell.called("files_upload")[0]!.args).toMatchObject({
    folder: "/flash",
    paths: ["C:\\Users\\me\\a.cfg", "C:\\Users\\me\\b.bin"],
  });
});

test("the device's selection downloads into the pane's folder with no folder to pick, asking over names there", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  await click("[data-local-open=backups]");
  expect(
    target
      .querySelector<HTMLButtonElement>("[data-local-action=download]")!
      .hasAttribute("disabled"),
  ).toBe(true);
  await tick("[data-files-select='running.cfg']");
  shell.answer("files_existing_locally", () => ["running.cfg"]);
  await click("[data-local-action=download]");

  expect(shell.called("files_existing_locally")[0]!.args).toEqual({
    folder: "C:\\Users\\me\\backups",
    names: ["running.cfg"],
  });
  expect(shell.called("files_download")).toHaveLength(0);
  expect(target.querySelector("[data-files-transfer-confirm]")).not.toBeNull();
  await click("[data-files-transfer-action=confirm]");
  expect(shell.called("files_download")[0]!.args).toMatchObject({
    id: 1,
    folder: "/flash",
    names: ["running.cfg"],
    into: "C:\\Users\\me\\backups",
    // The yes was for this name (#524).
    replace: ["running.cfg"],
  });
});

test("a download whose name is taken says the name it gets, at once and when done", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  await tick("[data-files-select='running.cfg']");
  shell.answer("files_download", () => [
    {
      id: 4,
      direction: "download",
      name: "running.cfg",
      remote: "/flash/running.cfg",
      local: "C:\\Users\\me\\running (2).cfg",
      savedAs: "running (2).cfg",
      resumeNote: null,
    },
  ]);
  await click("[data-local-action=download]");

  // Nothing there to replace: nothing is asked, and nothing may be replaced.
  expect(target.querySelector("[data-files-transfer-confirm]")).toBeNull();
  const call = shell.called("files_download")[0]!;
  expect(call.args.replace).toEqual([]);
  const row = target.querySelector("[data-transfer='4']")!;
  expect(row.querySelector(".transfer-name")!.textContent).toBe(
    "running.cfg as running (2).cfg",
  );

  (call.args.onUpdate as Channel<unknown>).onmessage({
    id: 4,
    state: {
      kind: "done",
      bytes: 5,
      hashes: null,
      size: "the size was checked",
      checked: true,
      placed: "this file was saved as running (2).cfg",
      verification: { kind: "off" },
      time: null,
      restarted: null,
    },
  });
  await settle();
  flushSync();
  expect(row.querySelector("[data-transfer-placed]")!.textContent).toContain(
    "saved as running (2).cfg",
  );
});

test("a folder's summary lists the files saved under another name", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  events[0]!.onmessage({
    kind: "connected",
    kept: false,
    notice: null,
    listing: {
      folder: "/flash",
      parent: "/",
      entries: [
        {
          name: "logs",
          kind: "folder",
          size: null,
          modified: 1,
          permissions: "rwxr-xr-x",
        },
      ],
    },
  });
  await settle();
  flushSync();
  shell.answer("plugin:dialog|open", () => "C:\\Users\\me");
  shell.answer("files_plan_download_folder", () => ({
    id: 3,
    direction: "download",
    name: "logs",
    source: "/flash/logs",
    target: "C:\\Users\\me\\logs",
    files: 1,
    folders: 1,
    bytes: 5,
    hidden: ["logs/.profile"],
    hiddenCount: 1,
    skipped: [],
    skippedCount: 0,
    notEnoughSpace: null,
    note: null,
  }));
  shell.answer("files_start_folder", () => ({
    run: 9,
    added: [],
    failures: [],
    failureCount: 0,
  }));
  shell.answer("files_folder_summary", () => ({
    done: 1,
    bytes: 5,
    failed: [],
    failedCount: 0,
    cancelled: 0,
    skipped: [],
    skippedCount: 0,
    renamed: [{ path: "logs/today.txt", reason: "saved as today (2).txt" }],
    renamedCount: 1,
    deleted: 0,
    deletesHeld: null,
  }));
  await click("[data-files-entry-action=download-folder]");
  expect(
    target.querySelector("[data-files-folder-hidden]")!.textContent,
  ).toContain("logs/.profile");
  await click("[data-files-transfer-action=confirm]");
  await settle();
  flushSync();
  expect(
    target.querySelector("[data-files-folder-line]")!.textContent,
  ).toContain("1 saved under another name");
  expect(
    target.querySelector("[data-files-folder-rename='logs/today.txt']")!
      .textContent,
  ).toContain("saved as today (2).txt");
});

test("the pane cannot transfer once the connection is lost", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  await tick("[data-local-select='a.cfg']");
  events[0]!.onmessage({ kind: "lost", reason: "gone", kept: false });
  await settle();
  flushSync();
  expect(
    target
      .querySelector<HTMLButtonElement>("[data-local-action=upload]")!
      .hasAttribute("disabled"),
  ).toBe(true);
});

test("after a typed path fails, Download here is off until a folder lists again", async () => {
  await connect();
  await click("[data-files-action=local-pane]");
  await tick("[data-files-select='running.cfg']");
  const download = () =>
    target.querySelector<HTMLButtonElement>("[data-local-action=download]")!;
  expect(download().disabled).toBe(false);
  shell.answer("files_list_local", () => {
    throw "C:\nowhere does not exist";
  });
  const form = target.querySelector("[data-local-pane] form")!;
  const input = form.querySelector<HTMLInputElement>("[data-local-path]")!;
  input.value = "C:\nowhere";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  form.dispatchEvent(new Event("submit", { cancelable: true }));
  await settle();
  flushSync();
  expect(download().disabled).toBe(true);
  shell.answer("files_list_local", () => HOME);
  await click("[data-local-action=refresh]");
  expect(download().disabled).toBe(false);
});
