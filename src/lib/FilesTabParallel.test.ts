// The Files tab's "At once" setting: how many transfers to the host run at
// the same time (#167).

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, TransferUpdate } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

const LISTING = { folder: "/flash", parent: "/", entries: [] };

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

async function type(value: string) {
  const box = target.querySelector<HTMLInputElement>("[data-files-parallel]")!;
  box.value = value;
  box.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  flushSync();
  return box;
}

/** What the core says it runs, as `files_parallel` answers. */
let running = 3;

beforeEach(() => {
  running = 3;
  shell.answer("files_parallel", () => running);
});

test("the box shows the core's number when the browser is connected, and sends nothing", async () => {
  running = 1;
  await show();
  await send({
    kind: "transferOnly",
    kept: false,
    reason: "no SFTP",
    hint: null,
    folder: null,
    lists: false,
  });
  const box = target.querySelector<HTMLInputElement>("[data-files-parallel]")!;
  expect(box.value).toBe("1");
  expect(shell.called("files_set_parallel")).toHaveLength(0);
  expect(target.querySelector("[data-files-parallel-note]")).not.toBeNull();
});

test("a number is sent to the core, held between 1 and 8", async () => {
  await show();
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  await type("5");
  await type("40");
  const box = await type("0");
  expect(shell.called("files_set_parallel").map((call) => call.args)).toEqual([
    { id: 1, count: 5 },
    { id: 1, count: 8 },
    { id: 1, count: 1 },
  ]);
  expect(box.value).toBe("1");
});

test("a number chosen while connecting is sent once connected, even when it is 3", async () => {
  await show();
  await type("3");
  shell.calls.length = 0;
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  expect(shell.called("files_set_parallel").map((call) => call.args)).toEqual([
    { id: 1, count: 3 },
  ]);
});

test("a number the device lowered shows after its notice", async () => {
  await show();
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  running = 2;
  await send({ kind: "notice", text: "The device does not take that many" });
  expect(
    target.querySelector<HTMLInputElement>("[data-files-parallel]")!.value,
  ).toBe("2");
});

test("what a login says of two hosts stays, one after the other (#497)", async () => {
  await show();
  const said = () =>
    target.querySelector("[data-files-notice]")?.textContent ?? null;
  await send({ kind: "notice", text: "the jump host bastion took SHA-1" });
  await send({ kind: "notice", text: "this device took SHA-1" });
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  expect(said()).toBe(
    "the jump host bastion took SHA-1; this device took SHA-1",
  );
  await send({ kind: "notice", text: "The device does not take that many" });
  expect(said()).toBe("The device does not take that many");
});

test("an overwrite in place that is refused can be asked for again", async () => {
  await show();
  await send({
    kind: "connected",
    notice: null,
    listing: LISTING,
    kept: false,
  });
  shell.answer("plugin:dialog|open", () => ["/tmp/a.cfg"]);
  shell.answer("files_present", () => []);
  let updates!: Channel<TransferUpdate>;
  shell.answer("files_upload", (args) => {
    updates = args.onUpdate as Channel<TransferUpdate>;
    return [
      {
        id: 1,
        direction: "upload",
        name: "a.cfg",
        remote: "/flash/a.cfg",
        local: "/tmp/a.cfg",
        savedAs: null,
        resumeNote: null,
      },
    ];
  });
  shell.answer("files_send_in_place", () => {
    throw "the connection is closed";
  });
  target
    .querySelector<HTMLButtonElement>("[data-files-action=upload]")!
    .click();
  await settle();
  updates.onmessage({
    id: 1,
    state: {
      kind: "failed",
      reason: "the device cannot rename",
      hint: null,
      partial: "",
      inPlaceOnly: true,
      notEnoughSpace: null,
      resumable: false,
      checksum: null,
    } as unknown as TransferUpdate["state"],
  });
  await settle();
  flushSync();
  const again = () =>
    target.querySelector<HTMLButtonElement>(
      "[data-transfer-action=overwrite-in-place]",
    );
  again()!.click();
  await settle();
  flushSync();
  expect(shell.called("files_send_in_place")).toHaveLength(1);
  expect(target.textContent).toContain("the connection is closed");
  expect(again()).not.toBeNull();
});
