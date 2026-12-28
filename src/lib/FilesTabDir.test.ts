// The Files tab on a device with no SFTP whose folders the app reads from
// its `dir` (#689): asked for by the user only, a file fetched from its row,
// and an answer the core did not understand shown as the device wrote it.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, DirAnswer } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>;

const FLASH: DirAnswer = {
  kind: "listed",
  listing: {
    folder: "flash:/",
    parent: null,
    entries: [
      { name: "crash", kind: "folder", size: 4096, modified: null },
      {
        name: "crashinfo_20261225",
        kind: "file",
        size: 2048,
        modified: "Dec 25 2026 21:40:59 +00:00",
      },
    ],
    space: { free: 3 * 1024 * 1024, total: 16 * 1024 * 1024 },
  },
};

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("files_open", (args) => {
    events = args.onEvent as Channel<BrowserEvent>;
    return 1;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("files_list_by_command", () => FLASH);
  shell.answer("files_existing_locally", () => []);
  profiles.vault = "off";
  target = document.createElement("div");
  document.body.append(target);
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await shows();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

async function shows() {
  await settle();
  flushSync();
}

async function opened(lists: boolean) {
  events.onmessage({
    kind: "transferOnly",
    reason: "the device offers no SFTP",
    hint: null,
    folder: "flash:",
    lists,
    kept: false,
  });
  await shows();
}

const at = <T extends HTMLElement>(selector: string) =>
  target.querySelector<T>(selector);

async function click(selector: string) {
  at<HTMLButtonElement>(selector)!.click();
  await shows();
}

const asked = () =>
  shell.called("files_list_by_command").map((call) => call.args);

test("nothing is listed until the user asks, and a folder opens", async () => {
  await opened(true);
  expect(at<HTMLInputElement>("[name=files-dir-path]")!.value).toBe("flash:");
  expect(asked()).toEqual([]);

  await click("[data-files-dir-action=list]");
  expect(asked()).toEqual([{ id: 1, path: "flash:" }]);
  expect(at("[data-files-dir-folder]")!.dataset.filesDirFolder).toBe("flash:/");
  expect(at("[data-files-space-free]")!.textContent).toBe("3.0 MiB");
  expect(
    at("[data-files-dir-entry=crashinfo_20261225]")!.textContent,
  ).toContain("Dec 25 2026 21:40:59 +00:00");
  // The top has no folder above it, and nothing here changes the device.
  expect(at<HTMLButtonElement>("[data-files-dir-action=up]")!.disabled).toBe(
    true,
  );
  expect(at("[data-files-dir]")!.textContent).not.toMatch(/Delete|Rename/);

  await click("[data-files-dir-open=crash]");
  expect(asked()[1]).toEqual({ id: 1, path: "flash:/crash" });
});

test("a device whose dir the app does not read has no list", async () => {
  await opened(false);
  expect(at("[data-files-dir]")).toBeNull();
  expect(at("[data-files-transfer-only]")!.textContent).toContain(
    "cannot list its files",
  );
});

test("a file is fetched from its row once there is a folder for it", async () => {
  await opened(true);
  await click("[data-files-dir-action=list]");
  await click("[data-files-dir-action=fetch]");
  // No local folder yet: the form has the path and asks for the folder.
  const into = at<HTMLInputElement>("[name=files-fetch-local]")!;
  expect(at<HTMLInputElement>("[name=files-fetch-remote]")!.value).toBe(
    "flash:/crashinfo_20261225",
  );
  expect(document.activeElement).toBe(into);
  expect(shell.called("files_fetch")).toEqual([]);

  into.value = "/home/me/in";
  into.dispatchEvent(new Event("input", { bubbles: true }));
  await click("[data-files-dir-action=fetch]");
  expect(shell.called("files_fetch")[0].args).toMatchObject({
    id: 1,
    remote: "flash:/crashinfo_20261225",
    into: "/home/me/in",
    replace: false,
  });
});

test("an answer not understood is shown as text, with no row to click", async () => {
  await opened(true);
  shell.answer("files_list_by_command", () => ({
    kind: "unread",
    reason: "its end is missing",
    text: "Directory of flash:/\n  12 something",
  }));
  await click("[data-files-dir-action=list]");
  expect(at("[data-files-dir-unread]")!.textContent).toContain(
    "its end is missing",
  );
  expect(at("[data-files-dir-text]")!.textContent).toContain("12 something");
  expect(at("[data-files-dir-entry]")).toBeNull();
});

test("a refusal is said, and the list that was there stays", async () => {
  await opened(true);
  await click("[data-files-dir-action=list]");
  shell.answer("files_list_by_command", () => {
    throw "flash:/crash was not listed: %Error opening flash:/crash";
  });
  await click("[data-files-dir-open=crash]");
  expect(at("[data-files-dir-error]")!.textContent).toContain("%Error opening");
  expect(at("[data-files-dir-folder]")).not.toBeNull();
});

test("a reconnect takes an old list off", async () => {
  await opened(true);
  await click("[data-files-dir-action=list]");
  await opened(true);
  expect(at("[data-files-dir-folder]")).toBeNull();
});

test("a folder with very many entries is drawn a part at a time", async () => {
  const entries = Array.from({ length: 5200 }, (_, n) => ({
    name: `f${n}`,
    kind: "file" as const,
    size: 1,
    modified: 100,
    permissions: "rw-r--r--",
  }));
  events.onmessage({
    kind: "connected",
    kept: false,
    notice: null,
    listing: { folder: "/flash", parent: "/", entries },
  } as unknown as BrowserEvent);
  await shows();
  const rows = () => target.querySelectorAll("[data-files-entry]").length;
  expect(rows()).toBe(5000);
  expect(at("[data-files-cut]")!.textContent).toContain(
    "first 5000 of 5200 entries",
  );
  await click("[data-files-show-more]");
  expect(rows()).toBe(5200);
  expect(at("[data-files-cut]")).toBeNull();
}, 60_000);
