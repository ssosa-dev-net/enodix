// A Files tab in a session window (#167): it shows beside the sessions with
// its own connection, tells the shell what closing it would lose, asks
// before closing the tab or the window, and a window with only Files tabs
// closes with a question of its own.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import SessionWindow from "./SessionWindow.svelte";
import { setActiveTransfers, setUnsavedEdit } from "./lib/fileTransfers.svelte";
import { hostSafety, setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { preferences } from "./lib/preferences.svelte";
import { profiles } from "./lib/profiles.svelte";
import type { BrowserEvent } from "./lib/files";
import type { WorkspaceView } from "./lib/workspace";
import {
  fakeShell,
  opened as attached,
  settle,
  type FakeShell,
} from "./test/shell";
import { checkWaitingLogins, twoFilesTabs } from "./test/twoFilesTabs";
import { workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;
let opened: Channel<BrowserEvent>[];

/** A layout of one pane holding a Files tab for each of `tabs` (`r<tab>`). */
function layout(revision = 1, tabs = [1]): Layout {
  return {
    root: { kind: "pane", id: 1, tabs, active: tabs[0] ?? null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      tabs.map((tab) => [
        String(tab),
        { kind: "view", view: "files", subject: `r${tab}` },
      ]),
    ),
    labels: {},
    revision,
  } as Layout;
}

/** The workspace the app has open, with the hosts the tabs name. */
const WORKSPACE = {
  revision: 1,
  root: "/ws",
  tree: {
    name: "Lab",
    path: "",
    folders: [],
    hosts: [
      { id: "r1", name: "r1" },
      { id: "r2", name: "r2" },
    ],
  },
  host_safety: {},
  host_roles: {},
};

beforeEach(() => {
  shell = fakeShell("session-1");
  opened = [];
  shell.answer("app_name", () => "enodix");
  shell.answer("session_window_take", () => ({
    sessions: [],
    closed: null,
    layout: layout(),
  }));
  shell.answer("workspace_current", () => WORKSPACE);
  shell.answer("files_open", (args) => {
    opened.push(args.onEvent as Channel<BrowserEvent>);
    return opened.length;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  profiles.vault = "unlocked";
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  setActiveTransfers("r1", 0);
  setUnsavedEdit("r1", false);
  profiles.vault = null;
});

async function show() {
  shown = mount(SessionWindow, { target: document.body });
  await settle();
  // The Files tab shows once the workspace it needs is read (the palette
  // and a Files tab open read it afresh).
  flushSync();
}

async function closeRequested() {
  await shell.emit("tauri://close-requested", null);
  await settle();
  flushSync();
}

const slot = () =>
  document.body.querySelector<HTMLElement>("[data-view-slot=files]");
const question = () =>
  document.body.querySelector<HTMLElement>("[data-confirm-close-window]");

test("a Files tab shows in the window with its host's name", async () => {
  await show();

  expect(slot()).not.toBeNull();
  const tab = document.body.querySelector("[data-tab-view=files]");
  expect(tab?.textContent).toContain("Files");
});

test("each Files tab tells the shell what closing it would lose", async () => {
  await show();
  shell.calls.length = 0;

  setActiveTransfers("r1", 2);
  await settle();
  setUnsavedEdit("r1", true);
  await settle();

  expect(shell.called("files_activity").map((call) => call.args)).toEqual([
    { tab: 1, transfers: 2, unsaved: false },
    { tab: 1, transfers: 2, unsaved: true },
  ]);
});

test("closing the window with nothing to lose closes it at once", async () => {
  await show();

  await closeRequested();

  expect(question()).toBeNull();
  expect(shell.called("session_window_close")).toHaveLength(1);
});

test("closing the window asks about transfers and unsaved text, and Cancel keeps it", async () => {
  await show();
  setActiveTransfers("r1", 2);
  setUnsavedEdit("r1", true);
  await settle();

  await closeRequested();

  const asked = question()!;
  expect(asked.dataset.closeWindowTransfers).toBe("2");
  expect(asked.dataset.closeWindowEdits).toBe("1");
  expect(asked.textContent).toContain("2 transfers");
  expect(asked.textContent).toContain("unsaved changes");
  // Only Files tabs to ask about: nothing to dock back.
  expect(asked.querySelector("[data-close-window=dock]")).toBeNull();
  expect(document.activeElement).toBe(
    asked.querySelector("[data-close-window=cancel]"),
  );
  asked.querySelector<HTMLButtonElement>("[data-close-window=cancel]")!.click();
  await settle();
  flushSync();
  expect(question()).toBeNull();
  expect(shell.called("session_window_close")).toHaveLength(0);
});

test("Close in that question closes the window", async () => {
  await show();
  setActiveTransfers("r1", 1);
  await settle();
  await closeRequested();

  question()!
    .querySelector<HTMLButtonElement>("[data-close-window=close]")!
    .click();
  await settle();

  expect(shell.called("session_window_close")).toHaveLength(1);
});

test("closing a Files tab with transfers running asks first, over its pane", async () => {
  shell.answer("session_window_take", () => ({
    sessions: [],
    closed: null,
    layout: layout(1, [1, 2]),
  }));
  shell.answer("layout_edit", () => ({
    layout: layout(2, [2]),
    created: null,
  }));
  await show();
  setActiveTransfers("r1", 1);
  await settle();

  document.body
    .querySelector<HTMLButtonElement>("[data-tab='1'] [data-tab-close]")!
    .click();
  await settle();
  flushSync();

  const asked = document.body.querySelector<HTMLElement>(
    "[data-confirm-close][data-confirm-transfers]",
  );
  expect(asked?.dataset.confirmTransfers).toBe("1");
  expect(shell.called("layout_edit")).toHaveLength(0);

  asked!.querySelector<HTMLButtonElement>("[data-confirm=close]")!.click();
  await settle();

  expect(shell.called("layout_edit").map((call) => call.args.edit)).toEqual([
    { kind: "closeTab", tab: 1 },
  ]);
});

test("closing the only tab, a Files tab, closes the window", async () => {
  await show();

  document.body
    .querySelector<HTMLButtonElement>("[data-tab='1'] [data-tab-close]")!
    .click();
  await settle();

  expect(shell.called("session_window_close")).toHaveLength(1);
});

test("a Files tab follows its host renamed in the main window, and is still asked about", async () => {
  await show();
  // Read as the window opened the tab.
  setWorkspace(WORKSPACE as unknown as WorkspaceView);
  await vi.waitFor(() => expect(opened).toHaveLength(1), 4_000);
  const moved = layout(2, [1, 2]);
  moved.kinds[1] = { kind: "view", view: "files", subject: "core1" };
  const tree = {
    ...WORKSPACE.tree,
    hosts: [
      { id: "core1", name: "core1" },
      { id: "r2", name: "r2" },
    ],
  };
  const production = { environment: "production", paste_line_delay_ms: 0 };

  await shell.emit("hosts-moved", {
    workspace: { ...WORKSPACE, tree, host_safety: { core1: production } },
    moves: [{ from: "r1", to: "core1" }],
    layout: moved,
  });
  await settle();
  flushSync();

  // The same tab with the same connection, and known as production's.
  const tab = document.body.querySelector("[data-host=core1]");
  expect(tab).not.toBeNull();
  expect(document.body.querySelector("[data-host=r1]")).toBeNull();
  expect(hostSafety("core1")?.environment).toBe("production");
  await vi.waitFor(() => expect(opened).toHaveLength(2));
  const opens = shell.called("files_open").map((call) => call.args.host);
  expect(opens).toEqual(["r1", "r2"]);

  setActiveTransfers("core1", 2);
  await settle();
  document.body
    .querySelector<HTMLButtonElement>("[data-tab='1'] [data-tab-close]")!
    .click();
  await settle();
  flushSync();
  const asked = document.body.querySelector<HTMLElement>(
    "[data-confirm-close][data-confirm-transfers]",
  );
  expect(asked?.dataset.confirmTransfers).toBe("2");
  expect(asked?.textContent).toContain("core1");
  setActiveTransfers("core1", 0);
});

/** The preferences the core has at first, before a window reads its own. */
const DEFAULTS = { ...preferences.current };

/** Shows the window with a session to `core-sw1` of the workspace at
 * `workspace`, and presses Files in the session's menu. */
async function filesOfASession(workspace: string) {
  const host = "core-sw1.yaml";
  const record = {
    ...attached(7).record,
    name: "core-sw1",
    title: "admin@core-sw1",
    host,
    workspace,
  };
  const session = (revision: number) =>
    ({
      ...layout(revision, [1]),
      kinds: { "1": { kind: "session" } },
    }) as unknown as Layout;
  shell.answer("session_window_take", () => ({
    sessions: [{ session: 7, tab: 1, snapshot: "", record }],
    closed: null,
    layout: session(1),
  }));
  shell.answer("session_windows_list", () => []);
  shell.answer("session_buttons", () => []);
  shell.answer("preferences_get", () => DEFAULTS);
  preferences.current = DEFAULTS;
  shell.answer("session_attach", () => ({
    ...attached(7),
    record,
    state: { state: "connected" },
    algorithms: [],
    logFailure: null,
    loginAnswered: null,
    backup: null,
  }));
  shell.answer("layout_edit", () => ({
    layout: { ...session(2) },
    created: null,
  }));
  await show();
  document.body
    .querySelector<HTMLButtonElement>("[data-session-menu]")!
    .click();
  await settle();
  flushSync();
  document.body
    .querySelector<HTMLButtonElement>("[data-session-action=files]")!
    .click();
  await settle();
  flushSync();
}

const said = () =>
  document.body.querySelector("[data-session-window-error]")?.textContent;

test("Files opens for the host of a session of the workspace open", async () => {
  shell.answer("workspace_current", () =>
    workspaceView("/ws/site-a", [{ id: "core-sw1.yaml", name: "core-sw1" }]),
  );
  await filesOfASession("/ws/site-a");

  expect(shell.called("layout_edit").map((call) => call.args.edit)).toEqual([
    {
      kind: "openView",
      view: "files",
      subject: "core-sw1.yaml",
      workspace: "/ws/site-a",
    },
  ]);
  expect(said()).toBeUndefined();
});

// Both workspaces have a core-sw1, for other devices (#518).
test("Files of a session does not open the host of another workspace, and says which to open", async () => {
  shell.answer("workspace_current", () =>
    workspaceView("/ws/site-b", [{ id: "core-sw1.yaml", name: "core-sw1" }]),
  );
  await filesOfASession("/ws/site-a");

  expect(shell.called("layout_edit")).toEqual([]);
  expect(shell.called("files_open")).toEqual([]);
  expect(said()).toBe(
    "core-sw1 belongs to the workspace site-a, but site-b is open now. Open site-a in the main window first.",
  );
});

test("Files of a session says which workspace to open when none is", async () => {
  shell.answer("workspace_current", () => null);
  await filesOfASession("/ws/site-a");

  expect(shell.called("layout_edit")).toEqual([]);
  expect(said()).toBe(
    "core-sw1 belongs to the workspace site-a, but no workspace is open now. Open site-a in the main window first.",
  );
});

test("a login question that waits in a Files tab has the keyboard once you go there (#653)", async () => {
  shell.answer("session_window_take", () => ({
    sessions: [],
    layout: twoFilesTabs(1, 2),
  }));
  setWorkspace(WORKSPACE as unknown as WorkspaceView);
  await show();
  await checkWaitingLogins(shell);
});
