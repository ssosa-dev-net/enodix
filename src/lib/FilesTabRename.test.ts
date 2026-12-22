// A host renamed or moved while its Files tab is open (#463): the tab goes
// on under the new id with the connection it has, what closing it would
// lose is asked about under that id, and closing it names its browser, by
// which the core knows the tab though the host's id went to another host.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import {
  activeTransfers,
  setActiveTransfers,
  setUnsavedEdit,
  unsavedEdit,
  unsavedEdits,
} from "./fileTransfers.svelte";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { reactiveProps } from "../test/reactive.svelte";
import type { BrowserEvent } from "./files";

let shell: FakeShell;
let events: Channel<BrowserEvent>[];
let mounted: ReturnType<typeof mount>[];

beforeEach(() => {
  shell = fakeShell();
  events = [];
  mounted = [];
  shell.answer("files_open", (args) => {
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("files_edit_open", () => ({
    path: "/flash/running.cfg",
    name: "running.cfg",
    text: "hostname r1\n",
    format: { encoding: "utf8", lineEnding: "lf", mixed: false },
    version: { size: 12, modified: 100, sha256: "aa" },
    notice: null,
  }));
  profiles.vault = "off";
});

afterEach(() => {
  for (const each of mounted) unmount(each);
  document.body.replaceChildren();
  profiles.vault = null;
});

/** `host`'s Files tab, connected, with text edited and not saved. */
async function edited(host: string) {
  const target = document.createElement("div");
  document.body.append(target);
  const props = reactiveProps({ host });
  const tab = mount(FilesTab, { target, props });
  mounted.push(tab);
  await settle();
  events[events.length - 1]!.onmessage({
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
          size: 18,
          modified: 100,
          permissions: "rw-r--r--",
        },
      ],
    },
  });
  await settle();
  flushSync();
  target.querySelector<HTMLElement>("[data-files-entry-action=edit]")!.click();
  await settle();
  flushSync();
  const area = target.querySelector<HTMLTextAreaElement>(
    "[data-files-editor-text]",
  )!;
  area.value = "hostname r2\n";
  area.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  flushSync();
  const close = async () => {
    mounted = mounted.filter((each) => each !== tab);
    unmount(tab);
    await settle();
  };
  return { target, props, close };
}

test("a renamed host's tab keeps its browser and closes under the new id", async () => {
  const { target, props, close } = await edited("r1");
  expect(unsavedEdit("r1")).toBe(true);

  props.host = "core1";
  flushSync();
  await settle();

  expect(shell.called("files_open")).toHaveLength(1);
  const area = target.querySelector<HTMLTextAreaElement>(
    "[data-files-editor-text]",
  )!;
  expect(area.value).toBe("hostname r2\n");
  expect(unsavedEdit("core1")).toBe(true);
  expect(unsavedEdit("r1")).toBe(false);

  await close();
  expect(shell.called("files_close_host").map((call) => call.args)).toEqual([
    { host: "core1", browser: 1 },
  ]);
  expect(unsavedEdits()).toBe(0);
});

test("a tab of a host that is gone closes without touching the one that took its id", async () => {
  const gone = await edited("gone");
  const moved = await edited("r1");

  moved.props.host = "gone";
  flushSync();
  await gone.close();

  expect(shell.called("files_close_host").map((call) => call.args)).toEqual([
    { host: "gone", browser: 1 },
  ]);
  expect(unsavedEdit("gone")).toBe(true);
  expect(unsavedEdits()).toBe(1);
});

test("two tabs on one id are counted together and forgotten one by one", () => {
  setActiveTransfers("gone", 2, "a");
  setActiveTransfers("gone", 3, "b");
  setUnsavedEdit("gone", true, "a");
  expect(activeTransfers("gone")).toBe(5);

  setActiveTransfers("gone", 0, "a");
  setUnsavedEdit("gone", false, "a");
  expect(activeTransfers("gone")).toBe(3);
  expect(activeTransfers()).toBe(3);
  setActiveTransfers("gone", 0, "b");
  expect(activeTransfers()).toBe(0);
});

test("a tab that never got a browser closes nothing of the host that took its id", async () => {
  // The vault was locked, say: `gone` was deleted with its tab at this.
  const answer = () => {
    throw "the vault is locked";
  };
  shell.answer("files_open", answer);
  const target = document.createElement("div");
  document.body.append(target);
  const tab = mount(FilesTab, { target, props: { host: "gone" } });
  await settle();
  flushSync();
  expect(shell.called("files_open")).toHaveLength(1);

  unmount(tab);
  await settle();

  expect(shell.called("files_close_host")).toHaveLength(0);
});
