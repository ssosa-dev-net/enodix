// Where the keyboard is in the Files tab once it connected, and after a form
// of its own closed: never on nothing, which would take a click to go on.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import { inventory } from "./inventory.svelte";
import { askForKeys } from "./keys";
import { profiles } from "./profiles.svelte";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, Listing } from "./files";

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
  inventory.workspace = null;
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
    lists: false,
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

test("a form that closes gives it back", async () => {
  await connected();
  const button = find("[data-files-action=new-folder]")!;
  button.focus();
  button.click();
  await settle();
  flushSync();
  expect(document.activeElement).toBe(find("[name=files-name]"));
  find("[data-files-name-action=cancel]")!.click();
  await settle();
  flushSync();
  expect(document.activeElement).toBe(button);
});

test("a form that closes over a login gives it to the login", async () => {
  await connected();
  find("[data-files-action=new-folder]")!.click();
  await settle();
  flushSync();
  await send({
    kind: "prompt",
    prompt: {
      id: 1,
      name: "",
      instructions: "",
      questions: [{ text: "Code: ", echo: false }],
    },
  } as unknown as BrowserEvent);
  expect(document.activeElement).toBe(find("[name=files-name]"));
  find("[data-files-name-action=cancel]")!.click();
  await settle();
  flushSync();
  expect(document.activeElement).toBe(find("[data-login-prompt] input"));
});

/** Types a folder's name in the form for one, as New folder opened it. */
async function nameFolder() {
  const button = find("[data-files-action=new-folder]") as HTMLButtonElement;
  button.focus();
  button.click();
  await settle();
  const name = find("[name=files-name]") as HTMLInputElement;
  name.value = "backup";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  find("[data-files-name-action=save]")!.click();
  await settle();
  flushSync();
  return button;
}

test("it is back once the device answered, as the buttons were off until then", async () => {
  await connected();
  const made = pending<Listing>();
  shell.answer("files_make_folder", () => made.promise);
  const button = await nameFolder();
  expect(button.disabled).toBe(true);
  made.resolve({ folder: "/flash", parent: "/", entries: [] });
  await settle();
  flushSync();
  expect(document.activeElement).toBe(button);
});

test("the question in place of a form gives it back to what had it before both", async () => {
  inventory.workspace = {
    host_safety: { r1: { environment: "production" } },
    tree: { folders: [], hosts: [] },
  } as never;
  await connected();
  const button = await nameFolder();
  const cancel = find("[data-files-confirm-action=cancel]")!;
  expect(document.activeElement).toBe(cancel);
  cancel.click();
  await settle();
  flushSync();
  expect(document.activeElement).toBe(button);
});
