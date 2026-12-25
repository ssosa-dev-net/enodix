// Closing the main window asks over whatever is open in it, and shortcuts
// wait for the answer to any question over the window (#628).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import App from "./App.svelte";
import { setUnsavedEdit } from "./lib/fileTransfers.svelte";
import { question as unsavedQuestion } from "./lib/hostDrafts.svelte";
import { inventory, remove, setWorkspace } from "./lib/inventory.svelte";
import { letNoneGo, lostComments } from "./lib/lostComments.svelte";
import { preferences } from "./lib/preferences.svelte";
import { fakeShell, pending, settle, type FakeShell } from "./test/shell";
import { workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

const HOST = "r1.yaml";
const LAYOUT = {
  root: { kind: "pane", id: 1, tabs: [], active: null },
  activePane: 1,
  group: [],
  groupSize: 0,
  groupRevision: 0,
  kinds: {},
  labels: {},
  revision: 1,
};

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;
const DEFAULTS = { ...preferences.current };

beforeEach(async () => {
  shell = fakeShell();
  for (const list of [
    "config_backed_up",
    "data_notices",
    "jobs_live",
    "layout_names",
    "reserved_keys",
    "script_session_grants",
    "script_session_questions",
    "session_buttons",
    "session_windows_list",
    "snippet_buttons",
    "workspaces_list",
  ])
    shell.answer(list, () => []);
  shell.answer("profiles_list", () => ({
    profiles: [],
    missing: [],
    secrets: [],
    proxy_logins: [],
    needs_vault: false,
    no_keychain: null,
  }));
  shell.answer("workspace_restore", () =>
    workspaceView("/ws", [{ id: HOST, name: "r1" }]),
  );
  shell.answer("preferences_get", () => ({ ...DEFAULTS }));
  shell.answer("layout_reset", () => LAYOUT);
  shell.answer("layout_edit", () => ({ layout: LAYOUT, created: null }));
  shell.answer("session_windows_files", () => ({ transfers: 0, edits: 0 }));
  shell.answer("host_login", () => ({ kind: "prompt" }));
  // Something to lose, so that closing the window asks.
  setUnsavedEdit(HOST, true);
  shown = mount(App, { target: document.body });
  await settled();
});

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  inventory.dialog = null;
  inventory.palette = false;
  letNoneGo();
  unsavedQuestion.current?.answer("cancel");
  setUnsavedEdit(HOST, false);
  preferences.current = DEFAULTS;
  setWorkspace(null);
});

async function settled() {
  for (let turn = 0; turn < 3; turn += 1) {
    await settle();
    flushSync();
  }
}

const find = <T extends HTMLElement>(selector: string) =>
  document.body.querySelector<T>(selector);

async function press(key: string, more: KeyboardEventInit = {}) {
  document.activeElement!.dispatchEvent(
    new KeyboardEvent("keydown", {
      key,
      bubbles: true,
      cancelable: true,
      ...more,
    }),
  );
  await settled();
}
const openPalette = () => press("k", { code: "KeyK", ctrlKey: true });

/** The Close button of the window, Alt+F4 or the taskbar. */
async function closeWindow() {
  await shell.emit("tauri://close-requested", null);
  await settled();
}

test("Cancel leaves the dialog below as it was, with the keyboard", async () => {
  inventory.dialog = {
    title: "Save filter",
    fields: [{ name: "name", label: "Name", value: "" }],
    confirm: "Save",
    onconfirm: () => Promise.resolve(null),
  };
  await settled();
  const field = find<HTMLInputElement>("[role=dialog] [name=name]")!;
  expect(document.activeElement).toBe(field);
  field.value = "core routers";

  await closeWindow();
  expect(find("[data-confirm-quit]")).not.toBeNull();
  await press("Escape");

  expect(find("[data-confirm-quit]")).toBeNull();
  expect(document.activeElement).toBe(field);
  expect(field.value).toBe("core routers");
});

test("the palette has the keyboard again, and gives it back itself", async () => {
  const row = find<HTMLElement>(`[data-host="${HOST}"]`)!;
  row.focus();
  await openPalette();
  const query = find("[name=palette-query]");
  expect(document.activeElement).toBe(query);

  await closeWindow();
  await press("Escape");
  expect(document.activeElement).toBe(query);

  await press("Escape");
  expect(query!.isConnected).toBe(false);
  expect(document.activeElement).toBe(row);
  // Held on, the key is not for what has the keyboard now.
  const onkeydown = vi.fn();
  row.addEventListener("keydown", onkeydown);
  await press("Escape", { repeat: true });
  expect(onkeydown).not.toHaveBeenCalled();
});

test("a question about comments is answered before the window asks", async () => {
  lostComments.current = { lost: [], answer: () => {} };
  await settled();

  await closeWindow();
  expect(find("[data-confirm-quit]")).toBeNull();

  lostComments.current = null;
  await settled();
  await closeWindow();
  expect(find("[data-confirm-quit]")).not.toBeNull();
});

test("shortcuts wait while unsaved edits are asked about", async () => {
  unsavedQuestion.current = {
    hosts: [HOST],
    snippets: [],
    doing: "closing the tab",
    error: null,
    answer: () => (unsavedQuestion.current = null),
  };
  await settled();

  await openPalette();
  expect(find("[name=palette-query]")).toBeNull();

  await press("Escape");
  await openPalette();
  expect(find("[name=palette-query]")).not.toBeNull();
});

test("Enter on a host puts the keyboard in its login form", async () => {
  find<HTMLElement>(`[data-host="${HOST}"]`)!.focus();

  await press("Enter");

  expect(document.activeElement).toBe(find("[name=username]"));
});

test("a login form that comes under a dialog leaves the keyboard there", async () => {
  const login = pending();
  shell.answer("host_login", () => login.promise);
  find<HTMLElement>(`[data-host="${HOST}"]`)!.focus();
  await press("Enter");
  inventory.dialog = {
    title: "Save filter",
    fields: [{ name: "name", label: "Name", value: "" }],
    confirm: "Save",
    onconfirm: () => Promise.resolve(null),
  };
  await settled();
  const field = find("[role=dialog] [name=name]");
  login.resolve({ kind: "prompt" });
  await settled();
  expect(find("[name=username]")).not.toBeNull();
  expect(document.activeElement).toBe(field);
});

test("a login form that comes late does not take the keyboard from a field", async () => {
  const login = pending();
  shell.answer("host_login", () => login.promise);
  find<HTMLElement>(`[data-host="${HOST}"]`)!.focus();
  await press("Enter");
  const filter = find("[aria-label='Filter hosts']")!;
  filter.focus();
  login.resolve({ kind: "prompt" });
  await settled();
  expect(find("[name=username]")).not.toBeNull();
  expect(document.activeElement).toBe(filter);
});

test("a question that the closing window brings is answered first", async () => {
  const count = pending();
  shell.answer("session_windows_files", () => count.promise);
  await closeWindow();
  // The field being typed in was saved as the window closed, and the core
  // asks about a comment.
  lostComments.current = { lost: [], answer: () => {} };
  count.resolve({ transfers: 0, edits: 0 });
  await settled();

  expect(find("[data-lost-comments]")).not.toBeNull();
  expect(find("[data-confirm-quit]")).toBeNull();
});

test("Delete folder asked again starts on Cancel", async () => {
  const view = workspaceView("/ws", [{ id: HOST, name: "r1" }], 2);
  view.tree.folders.push({
    ...workspaceView("/ws/Paris").tree,
    path: "Paris",
  });
  setWorkspace(view);
  let files = 1;
  shell.answer("folder_delete", () => ({
    kind: "needsConfirmation",
    contents: { files, hosts: files, unreadHosts: 0, seen: 7 },
    holds: `${files} hosts`,
  }));
  remove({ kind: "folder", path: "Paris" });
  await settled();
  const button = () => document.activeElement as HTMLButtonElement;
  expect(button().textContent!.trim()).toBe("Delete 1 file");

  // A pull put three more in it: Enter pressed twice by reflex keeps them.
  files = 4;
  button().click();
  await vi.waitFor(() =>
    expect(find("[role=dialog]")?.textContent).toContain("changed meanwhile"),
  );
  await settled();
  expect(button().textContent!.trim()).toBe("Cancel");
});
