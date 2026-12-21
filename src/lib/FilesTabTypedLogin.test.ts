// A login typed in the Files tab (#453): the core keeps it, not the page.
// Reconnect asks before it goes to a new address, with the terminal's card,
// and types it again once a device refused it; the file being edited and the
// folder shown outlive both questions.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, Listing } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

const LISTING: Listing = {
  folder: "/flash",
  parent: "/",
  entries: [
    {
      name: "running.cfg",
      kind: "file",
      size: 18,
      modified: 100,
      permissions: "rw-r--r--",
    },
  ],
};

const change = {
  host: "r1",
  name: "r1",
  profile: "",
  was: { address: "10.0.0.7", port: 22 },
  now: { address: "203.0.113.9", port: 22 },
  sendsSecret: true,
  jumpHost: false,
};

beforeEach(() => {
  shell = fakeShell();
  events = [];
  shell.answer("files_open", (args) => {
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
  shell.answer("host_login", () => ({ kind: "prompt" }));
  shell.answer("files_edit_open", () => ({
    path: "/flash/running.cfg",
    name: "running.cfg",
    text: "hostname r1\n",
    format: { encoding: "utf8", lineEnding: "lf", mixed: false },
    version: { size: 12, modified: 100, sha256: "aa" },
    notice: null,
  }));
  profiles.vault = "off";
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

/** From now on the shell asks about `changes` before a kept login goes. */
function hostMoved(changes: unknown[]) {
  shell.answer("files_open", (args) => {
    if (args.credentials === null && !(args.confirmed as unknown[]).length)
      throw {
        reason: "r1 was 10.0.0.7 and is now 203.0.113.9",
        confirm: { host: "r1", changes },
      };
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
}

const find = <T extends Element = HTMLButtonElement>(selector: string) =>
  target.querySelector<T>(selector);
const state = () => find<HTMLElement>("[data-view=files]")!.dataset.filesState;
const calls = () => shell.called("files_open").map((call) => call.args);

/** What the shell sends on the latest browser's channel. */
async function send(event: BrowserEvent) {
  events[events.length - 1]!.onmessage(event);
  await settle();
  flushSync();
}

async function click(selector: string) {
  find(selector)!.click();
  await settle();
  flushSync();
}

/** Types a login into the tab's form and sends it. */
async function logIn(password = "typed secret") {
  const form = find<HTMLElement>("[data-files-login]")!;
  const inputs = form.querySelectorAll("input");
  for (const [at, value] of ["admin", password].entries()) {
    inputs[at]!.value = value;
    inputs[at]!.dispatchEvent(new Event("input"));
  }
  flushSync();
  await click("[data-files-login] button[type=submit]");
}

/** The tab open on `/flash` with a login typed in it. */
async function open() {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  flushSync();
  await logIn();
  await connected();
}

const connected = () =>
  send({ kind: "connected", notice: null, listing: LISTING, kept: true });
const lost = (kept = true) => send({ kind: "lost", reason: "no answer", kept });
const reconnect = "[data-files-action=reconnect]";

test("Reconnect names the browser before and sends no password", async () => {
  await open();
  await lost();
  await click(reconnect);
  expect(calls()).toHaveLength(2);
  expect(calls()[0]).toMatchObject({
    credentials: { username: "admin", password: "typed secret" },
    before: null,
  });
  expect(calls()[1]).toMatchObject({
    credentials: null,
    folder: "/flash",
    before: 1,
    confirmed: [],
  });
  // The core closes it as it opens the next one.
  expect(shell.called("files_close")).toHaveLength(0);
});

test("a typed login goes to a new address only after the card's yes", async () => {
  await open();
  await click("[data-files-entry-action=edit]");
  const text = find<HTMLTextAreaElement>("[data-files-editor-text]")!;
  text.value = "hostname r2\n";
  text.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  await lost();
  hostMoved([change]);

  await click(reconnect);
  expect(find("[data-address-check]")!.textContent).toContain(
    "The password you typed would go where it has not gone",
  );
  // The tab is as it was: what is being edited, and the way to try again.
  expect(state()).toBe("lost");
  expect(find<HTMLTextAreaElement>("[data-files-editor-text]")!.value).toBe(
    "hostname r2\n",
  );
  await click("[data-address-check=stop]");
  expect(find("[data-address-check]")).toBeNull();
  expect(find(reconnect)).not.toBeNull();
  expect(calls()).toHaveLength(2);

  await click(reconnect);
  await click("[data-address-check=go]");
  expect(
    calls()
      .slice(1)
      .map((call) => [call.before, call.confirmed, call.folder]),
  ).toEqual([
    [1, [], "/flash"],
    [1, [], "/flash"],
    [1, [change], "/flash"],
  ]);
  // No stored login goes there: nothing is kept for one.
  expect(shell.called("login_address_accept")).toHaveLength(0);
  await connected();
  expect(state()).toBe("connected");
  expect(find<HTMLTextAreaElement>("[data-files-editor-text]")!.value).toBe(
    "hostname r2\n",
  );
});

test("a jump host's stored login on the same card is kept for it", async () => {
  const jump = { ...change, host: "b", profile: "hop", jumpHost: true };
  await open();
  await lost();
  hostMoved([change, jump]);
  await click(reconnect);
  await click("[data-address-check=go]");
  expect(shell.called("login_address_accept").map((call) => call.args)).toEqual(
    [{ id: "r1", changes: [change, jump] }],
  );
  expect(calls().at(-1)!.confirmed).toEqual([change, jump]);
});

test("a refused login brings the form back, and the folder with it", async () => {
  await open();
  await lost();
  await click(reconnect);
  await send({ kind: "failed", reason: "authentication failed", kept: false });
  expect(find("[data-files-reason]")!.textContent).toContain(
    "authentication failed",
  );
  await click(reconnect);
  // Not sent again: asked, with the username there.
  expect(calls()).toHaveLength(2);
  const inputs = target.querySelectorAll<HTMLInputElement>(
    "[data-files-login] input",
  );
  expect([...inputs].map((input) => input.value)).toEqual(["admin", ""]);

  await logIn("the new one");
  expect(calls()[2]).toMatchObject({
    credentials: { username: "admin", password: "the new one" },
    folder: "/flash",
    before: 2,
  });
});

test("over SCP a login refused to a transfer brings the form back", async () => {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  flushSync();
  await logIn();
  await send({
    kind: "transferOnly",
    reason: "no SFTP",
    hint: null,
    folder: null,
    kept: true,
  });
  await lost(false);
  await click(reconnect);
  expect(calls()).toHaveLength(1);
  expect(find("[data-files-login]")).not.toBeNull();
});

test("a device not reached leaves the typed login for the next try", async () => {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  flushSync();
  await logIn();
  await send({ kind: "failed", reason: "no route", kept: true });
  await click(reconnect);
  expect(find("[data-files-login]")).toBeNull();
  expect(calls()).toHaveLength(2);
  expect(calls()[1]!.credentials).toBeNull();
});
