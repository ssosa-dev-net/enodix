// Closing the main window asks over whatever is open in it, and shortcuts
// wait for the answer to any question over the window (#628).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import App from "./App.svelte";
import { setUnsavedEdit } from "./lib/fileTransfers.svelte";
import {
  edit,
  question as unsavedQuestion,
  revertAll,
} from "./lib/hostDrafts.svelte";
import {
  inventory,
  newHost,
  openDetails,
  remove,
  removeHostsOf,
  rename,
  setWorkspace,
} from "./lib/inventory.svelte";
import { letNoneGo, lostComments } from "./lib/lostComments.svelte";
import { preferences } from "./lib/preferences.svelte";
import { fakeShell, pending, settle, type FakeShell } from "./test/shell";
import { findHost, type Host } from "./lib/workspace";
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
  shell.answer("session_windows_live", () => 0);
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
  lostComments.current = null;
  unsavedQuestion.current?.answer("cancel");
  revertAll();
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

test("a login form is gone once its host connected", async () => {
  const host = () => find<HTMLElement>(`[data-host="${HOST}"]`)!;
  host().focus();
  await press("Enter");
  expect(find("[data-credentials-hint]")).not.toBeNull();
  // Set up meanwhile: the host connects, and its tab is closed again.
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("layout_edit", () => ({ layout: LAYOUT, created: 7 }));
  host().focus();
  await press("Enter");
  expect(find("[data-credentials-hint]")).toBeNull();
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

function describedAs(description: string | null) {
  const view = workspaceView("/ws", [{ id: HOST, name: "r1" }], 2);
  const settings = { web_links: [], forwards: [], buttons: [], serial: {} };
  Object.assign(view.tree, { description, settings, tags: [] });
  return view;
}

/** The description of the workspace's folder, typed in its details. */
async function typeDescription(text: string) {
  setUnsavedEdit(HOST, false);
  setWorkspace(describedAs(null));
  openDetails({ kind: "folder", path: "" });
  await settled();
  const box = find<HTMLTextAreaElement>("[name=folder-description]")!;
  box.focus();
  box.value = text;
  box.dispatchEvent(new Event("input", { bubbles: true }));
  // As a browser does when the box is left.
  box.addEventListener("blur", () =>
    box.dispatchEvent(new Event("change", { bubbles: true })),
  );
  return box;
}

test("closing asks about a description that changed on disk (#650)", async () => {
  shell.answer("folder_set_description", () => {
    throw { changedOnDisk: { why: "it was changed", now: "Pulled" } };
  });
  const box = await typeDescription("Typed");

  await closeWindow();
  expect(find("[data-confirm-quit]")!.textContent).toMatch(
    /What you typed as the description of the workspace folder is not saved\. Closing\s+drops the unsaved text and closes\s+every window\./,
  );
  expect(shell.called("main_window_close")).toEqual([]);

  await press("Escape");
  expect(find("[data-changed-keep=mine]")).not.toBeNull();
  expect(box.value).toBe("Typed");
});

test("closing waits for a description being saved, then asks nothing", async () => {
  const saved = pending();
  shell.answer("folder_set_description", () => saved.promise);
  await typeDescription("Typed");

  await closeWindow();
  expect(shell.called("folder_set_description")).toHaveLength(1);
  expect(shell.called("main_window_close")).toEqual([]);
  expect(find("[data-confirm-quit]")).toBeNull();

  saved.resolve({ workspace: describedAs("Typed"), result: null });
  await settled();
  expect(find("[data-confirm-quit]")).toBeNull();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

test("closing asks if a description's save does not end", async () => {
  const saved = pending();
  shell.answer("folder_set_description", () => saved.promise);
  await typeDescription("Typed");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const closing = shell.emit("tauri://close-requested", null);
    await vi.advanceTimersByTimeAsync(6000);
    await closing;
    flushSync();
  } finally {
    vi.useRealTimers();
  }
  expect(shell.called("main_window_close")).toEqual([]);
  expect(find("[data-confirm-quit]")).not.toBeNull();
  saved.reject("over");
});

test("a description that cannot be saved keeps the window open, saying why", async () => {
  shell.answer("folder_set_description", () => {
    throw "cannot write _folder.yaml: access is denied";
  });
  await typeDescription("Typed");

  await closeWindow();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(find("[data-confirm-quit]")).toBeNull();
  expect(document.body.textContent).toContain("access is denied");

  // Said once: the next close is not held up.
  await closeWindow();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

test("a rename that fails as the window closes keeps it open, saying why", async () => {
  setUnsavedEdit(HOST, false);
  const renamed = pending();
  shell.answer("host_rename", () => renamed.promise);
  rename({ kind: "host", id: HOST });
  await settled();
  find("[role=dialog] [type=submit]")!.click();
  await settled();

  await closeWindow();
  renamed.reject("cannot write r2.yaml: access is denied");
  await settled();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(find("[role=dialog] [role=alert]")!.textContent).toContain(
    "access is denied",
  );

  // Said once: the next close is not held up.
  await closeWindow();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

test("a rename in a dialog closed meanwhile keeps the window open as it fails", async () => {
  setUnsavedEdit(HOST, false);
  const renamed = pending();
  shell.answer("host_rename", () => renamed.promise);
  rename({ kind: "host", id: HOST });
  await settled();
  find("[role=dialog] [type=submit]")!.click();
  await settled();
  await press("Escape");
  expect(find("[role=dialog]")).toBeNull();

  await closeWindow();
  renamed.reject("cannot write r2.yaml: access is denied");
  await settled();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(document.body.textContent).toContain("access is denied");
});

test.each(["fails", "succeeds"])(
  "closing waits for a new host its dialog still makes, which %s",
  async (end) => {
    setUnsavedEdit(HOST, false);
    const made = pending();
    shell.answer("host_create", () => made.promise);
    newHost("");
    await settled();
    find("[role=dialog] [type=submit]")!.click();
    await settled();

    await closeWindow();
    expect(shell.called("main_window_close")).toEqual([]);
    if (end === "fails") made.reject("a host with that name is there");
    else made.resolve({ workspace: describedAs(null), result: HOST });
    await settled();
    if (end === "fails") {
      expect(shell.called("main_window_close")).toEqual([]);
      expect(find("[role=dialog] [role=alert]")!.textContent).toContain(
        "a host with that name is there",
      );
    } else expect(shell.called("main_window_close")).toHaveLength(1);
  },
);

test("hosts that could not be deleted keep the window open, saying which", async () => {
  setUnsavedEdit(HOST, false);
  const deleted = pending();
  shell.answer("hosts_delete", () => deleted.promise);
  removeHostsOf([HOST]);
  await settled();
  find("[role=dialog] [type=submit]")!.click();
  await settled();

  await closeWindow();
  deleted.resolve({
    workspace: describedAs(null),
    result: { deleted: [], failed: [{ host: HOST, reason: "in use" }] },
  });
  await settled();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(document.body.textContent).toContain(`${HOST} (in use)`);
});

test("a folder that asks before it goes keeps the window open", async () => {
  const view = describedAs(null);
  view.tree.folders.push({
    ...workspaceView("/ws/Paris").tree,
    path: "Paris",
  });
  setUnsavedEdit(HOST, false);
  setWorkspace(view);
  const asked = pending();
  shell.answer("folder_delete", () => asked.promise);
  remove({ kind: "folder", path: "Paris" });
  await settled();

  await closeWindow();
  asked.resolve({
    kind: "needsConfirmation",
    contents: { files: 1, hosts: 1, unreadHosts: 0, seen: 7 },
    holds: "1 host",
  });
  await settled();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(find("[role=dialog]")!.textContent).toContain("Delete 1 file");
});

test.each(["Discard", "Save again"])(
  "%s after a host could not be renamed closes the window",
  async (then) => {
    setUnsavedEdit(HOST, false);
    let taken = true;
    shell.answer("host_rename", () => {
      if (taken) throw "there is a host r2 already";
      return {
        workspace: workspaceView("/ws", [{ id: "r2.yaml", name: "r2" }], 2),
        result: "r2.yaml",
        moved: [{ from: HOST, to: "r2.yaml" }],
        notRewritten: [],
        left: [],
      };
    });
    edit(findHost(inventory.workspace!.tree, HOST)!, { name: "r2" });
    await closeWindow();
    find("[data-unsaved=save]")!.click();
    await settled();
    expect(find("[data-unsaved-error]")!.textContent).toContain(
      "there is a host r2 already",
    );
    expect(shell.called("main_window_close")).toEqual([]);

    taken = false;
    find(`[data-unsaved=${then === "Discard" ? "discard" : "save"}]`)!.click();
    await settled();
    expect(shell.called("host_rename")).toHaveLength(
      then === "Discard" ? 1 : 2,
    );
    expect(shell.called("main_window_close")).toHaveLength(1);
  },
);

test.each([
  ["Cancel", "cancel"],
  ["Remove", "remove"],
])(
  "%s on the question about a description's comments keeps the window open",
  async (_, answer) => {
    shell.answer("folder_set_description", () => {
      if (shell.called("comments_let_go").length > 0)
        return { workspace: describedAs("Typed"), result: null };
      throw {
        losesComments: [{ file: "_folder.yaml", comments: ["# rack 4"] }],
        askedAt: { root: "/ws", revision: 2 },
      };
    });
    await typeDescription("Typed");

    await closeWindow();
    expect(find("[data-lost-comments]")).not.toBeNull();
    find(`[data-lost-comments-answer=${answer}]`)!.click();
    await settled();

    expect(find("[data-lost-comments]")).toBeNull();
    expect(find("[data-confirm-quit]")).toBeNull();
    expect(shell.called("main_window_close")).toEqual([]);
  },
);

test("Close pressed again while a description is saved closes once", async () => {
  const saved = pending();
  shell.answer("folder_set_description", () => saved.promise);
  await typeDescription("Typed");
  await closeWindow();
  await closeWindow();
  saved.resolve({ workspace: describedAs("Typed"), result: null });
  await settled();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

test("Save, then Remove on the comments of a host, closes the window", async () => {
  setUnsavedEdit(HOST, false);
  shell.answer("host_save", ({ host }) => {
    if (shell.called("comments_let_go").length > 0)
      return {
        workspace: workspaceView("/ws", [host as Partial<Host>], 2),
        result: null,
      };
    throw {
      losesComments: [{ file: HOST, comments: ["# rack 4"] }],
      askedAt: { root: "/ws", revision: 1 },
    };
  });
  edit(findHost(inventory.workspace!.tree, HOST)!, { address: "192.0.2.1" });
  await closeWindow();
  find("[data-unsaved=save]")!.click();
  await settled();
  find("[data-lost-comments-answer=remove]")!.click();
  await settled();
  expect(shell.called("main_window_close")).toHaveLength(1);
});
