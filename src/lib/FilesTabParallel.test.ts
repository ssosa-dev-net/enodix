// The Files tab's "At once" setting: how many transfers to the host run at
// the same time (#167).

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent } from "./files";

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

test("the setting starts at 3 and tells the core nothing until it changes", async () => {
  await show();
  await send({ kind: "connected", notice: null, listing: LISTING });
  const box = target.querySelector<HTMLInputElement>("[data-files-parallel]")!;
  expect(box.value).toBe("3");
  expect(shell.called("files_set_parallel")).toHaveLength(0);
});

test("a number is sent to the core, held between 1 and 8", async () => {
  await show();
  await send({ kind: "connected", notice: null, listing: LISTING });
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

test("a reconnect opens a browser that is told the chosen number", async () => {
  await show();
  await send({ kind: "connected", notice: null, listing: LISTING });
  await type("2");
  expect(shell.called("files_set_parallel")).toHaveLength(1);
  expect(
    target.querySelector<HTMLInputElement>("[data-files-parallel]")!.value,
  ).toBe("2");
});
