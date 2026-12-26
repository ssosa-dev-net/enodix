// The Files tab's Permissions… action and Keep file times switch (#167).

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, Permissions } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

const LISTING = {
  folder: "/flash",
  parent: "/",
  entries: [
    {
      name: "running.cfg",
      kind: "file" as const,
      size: 5,
      modified: 1,
      permissions: "rw-r--r--",
    },
  ],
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
}

async function send(event: BrowserEvent) {
  events[events.length - 1]!.onmessage(event);
  await settle();
  flushSync();
}

const click = async (selector: string) => {
  target.querySelector<HTMLElement>(selector)!.click();
  await settle();
  flushSync();
};

test("Permissions… on an entry opens the dialog; a change is said and the folder listed again", async () => {
  const now: Permissions = {
    mode: 0o600,
    text: "rw-------",
    octal: "0600",
    owner: "1000",
    group: "1000",
    kind: "file",
  };
  shell.answer("files_permissions", () => ({
    ...now,
    mode: 0o644,
    text: "rw-r--r--",
    octal: "0644",
  }));
  shell.answer("files_set_permissions", () => now);
  shell.answer("files_list", () => LISTING);
  await show();
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  await click(
    "[data-files-entry='running.cfg'] [data-files-entry-action=permissions]",
  );
  expect(target.querySelector("[data-files-permissions]")).not.toBeNull();
  const octal = target.querySelector<HTMLInputElement>(
    "[data-files-permissions-octal]",
  )!;
  octal.value = "0600";
  octal.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  flushSync();
  await click("[data-files-permissions-action=apply]");
  expect(target.querySelector("[data-files-permissions]")).toBeNull();
  expect(target.querySelector("[data-files-notice]")!.textContent).toContain(
    "rw-------",
  );
  expect(shell.called("files_list").length).toBeGreaterThan(0);
});

test("over SCP the tab says permissions cannot be changed, and offers no action", async () => {
  await show();
  await send({
    kind: "transferOnly",
    kept: false,
    reason: "no SFTP",
    hint: null,
    folder: null,
    lists: false,
  });
  expect(
    target.querySelector("[data-files-permissions-unavailable]")!.textContent,
  ).toContain("transfer only");
  expect(
    target.querySelector("[data-files-entry-action=permissions]"),
  ).toBeNull();
});

test("over SCP the time is sent only when its own box, off as it starts, is ticked", async () => {
  await show();
  await send({
    kind: "transferOnly",
    kept: false,
    reason: "no SFTP",
    hint: null,
    folder: null,
    lists: false,
  });
  const box = target.querySelector<HTMLInputElement>(
    "[data-files-keep-times-scp]",
  )!;
  expect(box.checked).toBe(false);
  expect(shell.called("files_set_keep_times_scp")).toHaveLength(0);
  box.click();
  await settle();
  expect(shell.called("files_set_keep_times_scp")[0]!.args).toEqual({
    id: 1,
    keep: true,
  });
});

test("Keep file times is on, and switching it off tells the browser", async () => {
  await show();
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  const box = target.querySelector<HTMLInputElement>(
    "[data-files-keep-times]",
  )!;
  expect(box.checked).toBe(true);
  expect(shell.called("files_set_keep_times")).toHaveLength(0);
  box.click();
  await settle();
  expect(shell.called("files_set_keep_times")[0]!.args).toEqual({
    id: 1,
    keep: false,
  });
});
