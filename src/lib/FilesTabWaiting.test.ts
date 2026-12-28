// What the Files tab says while a login waits for the user's security key
// (#124): there is no terminal to say it in.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>;

const TOUCH = "touch your security key (id_ed25519_sk) for 10.0.0.7";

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
  profiles.vault = "off";
  target = document.createElement("div");
  document.body.append(target);
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  flushSync();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

async function send(event: BrowserEvent) {
  events.onmessage(event);
  await settle();
  flushSync();
}

const waits = () => target.querySelector<HTMLElement>("[data-waits-for]");

test("the tab says to touch the key until the login goes on", async () => {
  expect(waits()).toBeNull();
  await send({ kind: "waiting", text: TOUCH });
  expect(waits()!.textContent).toContain(
    "Touch your security key (id_ed25519_sk) for 10.0.0.7.",
  );
  // For a screen reader too.
  expect(waits()!.getAttribute("role")).toBe("status");
  await send({ kind: "waiting", text: null });
  expect(waits()).toBeNull();
});

test("its Cancel gives the login up", async () => {
  await send({ kind: "waiting", text: TOUCH });
  target.querySelector<HTMLButtonElement>("[data-waits-for-cancel]")!.click();
  await settle();
  expect(shell.called("files_cancel").map((call) => call.args)).toEqual([
    { id: 1 },
  ]);
  await send({
    kind: "failed",
    reason: "the login was cancelled",
    kept: false,
  });
  expect(waits()).toBeNull();
});

test("over SCP a transfer's own login says it too", async () => {
  await send({
    kind: "transferOnly",
    reason: "the device offers no SFTP",
    hint: null,
    folder: null,
    lists: false,
    kept: false,
  });
  await send({ kind: "waiting", text: TOUCH });
  expect(waits()!.textContent).toContain("Touch your security key");
  await send({ kind: "waiting", text: null });
  expect(waits()).toBeNull();
});

test("a tab closed while its login is looked up connects to nothing", async () => {
  unmount(shown!);
  shell.calls.length = 0;
  const login = pending<unknown>();
  shell.answer("host_login", () => login.promise);
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  expect(shell.called("host_login")).toHaveLength(1);
  unmount(shown);
  shown = null;
  login.resolve({ kind: "profile", profile: "lab", username: "admin" });
  await settle();
  expect(shell.called("files_open")).toEqual([]);
});
