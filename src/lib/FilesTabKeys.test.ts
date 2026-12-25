// Where the keyboard is in the Files tab once it connected:
// never on nothing, which would take a click to go on.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { askForKeys } from "./keys";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent } from "./files";

let shell: FakeShell;
let slot: HTMLElement;
let terminal: HTMLTextAreaElement;
let shown: ReturnType<typeof mount>;
let events: Channel<BrowserEvent>;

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
  terminal = document.body.appendChild(document.createElement("textarea"));
  slot = document.body.appendChild(document.createElement("div"));
  slot.className = "slot";
  slot.dataset.tab = "1";
  slot.dataset.viewActive = "true";
  terminal.focus();
  // As the user opens the tab.
  askForKeys();
  shown = mount(FilesTab, { target: slot, props: { host: "r1" } });
  await settle();
  flushSync();
});

afterEach(() => {
  void unmount(shown);
  slot.remove();
  terminal.remove();
  profiles.vault = null;
});

async function send(event: BrowserEvent) {
  events.onmessage(event);
  await settle();
  flushSync();
}
const connected = () =>
  send({
    kind: "connected",
    kept: false,
    notice: null,
    listing: { folder: "/flash", parent: "/", entries: [] },
  });
const scpOnly = () =>
  send({
    kind: "transferOnly",
    reason: "no SFTP",
    hint: null,
    folder: null,
    kept: false,
  });
const find = (selector: string) => slot.querySelector<HTMLElement>(selector);

test("the path has it once connected", async () => {
  await connected();
  expect(document.activeElement).toBe(find("[data-files-path]"));
});

test("over SCP the file to send has it", async () => {
  await scpOnly();
  expect(document.activeElement).toBe(find("[name=files-send-local]"));
});

test("it stays where the user went meanwhile", async () => {
  const other = slot.appendChild(document.createElement("input"));
  other.focus();
  await connected();
  expect(document.activeElement).toBe(other);
});

test("it is left alone while another pane is the active one", async () => {
  delete slot.dataset.viewActive;
  await connected();
  expect(document.activeElement).toBe(terminal);
});
