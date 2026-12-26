// A Files tab when the vault is locked (#96): the login it typed is
// dropped, and a new login waits for the master password, which the tab
// offers to take.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent } from "./files";

const LOCKED =
  "the vault was locked, and the login kept for these transfers with it: unlock it and connect again";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

beforeEach(() => {
  shell = fakeShell();
  events = [];
  shell.answer("files_open", (args) => {
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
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
  flushSync();
}

/** What the shell sends on the latest browser's channel. */
async function send(event: BrowserEvent) {
  events[events.length - 1]!.onmessage(event);
  await settle();
  flushSync();
}

async function lock() {
  profiles.vault = "locked";
  await shell.emit("vault-changed", "locked");
  await settle();
}

const transferOnly: BrowserEvent = {
  kind: "transferOnly",
  kept: false,
  reason: "no SFTP",
  hint: null,
  folder: null,
  lists: false,
};

test("a lock offers Unlock, and the tab connects again once unlocked", async () => {
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  await show();
  await send(transferOnly);
  expect(target.querySelector("[data-files-vault-locked]")).toBeNull();

  await lock();
  await send({ kind: "lost", reason: LOCKED, kept: false });
  target
    .querySelector<HTMLButtonElement>("[data-files-action=unlock]")!
    .click();
  flushSync();

  const card = target.querySelector("[data-vault-unlock-card]")!;
  // The app's own question, marked as such (#345).
  expect(card.hasAttribute("data-app-question")).toBe(true);
  expect(card.querySelector(".app-mark")?.textContent).toBe("This app asks");
  const password = card.querySelector<HTMLInputElement>(
    "[name=vault-unlock-card-password]",
  )!;
  password.value = "the master";
  password.dispatchEvent(new Event("input"));
  card.querySelector("form")!.requestSubmit();
  await settle();

  expect(shell.called("vault_unlock").map((call) => call.args)).toEqual([
    { password: "the master" },
  ]);
  expect(shell.called("files_open")).toHaveLength(2);
  expect(shell.called("files_open")[1]!.args.credentials).toBeNull();
});

test("a lock drops the login typed in the tab: it is asked again", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  const form = target.querySelector("[data-files-login] form")!;
  const [username, password] = form.querySelectorAll("input");
  username!.value = "admin";
  username!.dispatchEvent(new Event("input"));
  password!.value = "typed secret";
  password!.dispatchEvent(new Event("input"));
  flushSync();
  form.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
  await settle();
  expect(shell.called("files_open")[0]!.args.credentials).toEqual({
    username: "admin",
    password: "typed secret",
  });
  await send(transferOnly);

  await lock();
  await send({ kind: "lost", reason: LOCKED, kept: false });
  target
    .querySelector<HTMLButtonElement>("[data-files-action=reconnect]")!
    .click();
  await settle();
  flushSync();

  // Not sent again: the login is asked.
  expect(shell.called("files_open")).toHaveLength(1);
  expect(target.querySelector("[data-files-login]")).not.toBeNull();
});
