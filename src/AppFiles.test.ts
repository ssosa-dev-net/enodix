// The main window's question before a Files tab closes (#106): a rename in
// the tree can close that tab while it asks (#463).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import App from "./App.svelte";
import { setActiveTransfers } from "./lib/fileTransfers.svelte";
import { renameTo, setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { fakeShell, settle, type FakeShell } from "./test/shell";
import { checkWaitingLogins, twoFilesTabs } from "./test/twoFilesTabs";
import { rootAt, workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;

/** A layout of one pane with a Files tab for each host of `files`, by its
 * tab. */
function layout(revision: number, files: Record<number, string>): Layout {
  const tabs = Object.keys(files).map(Number);
  return {
    root: { kind: "pane", id: 1, tabs, active: tabs[0] ?? null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      tabs.map((tab) => [
        String(tab),
        { kind: "view", view: "files", subject: files[tab] },
      ]),
    ),
    labels: {},
    revision,
  } as Layout;
}

/** The workspace open, holding `hosts`. */
const workspace = (revision: number, hosts: string[]) =>
  workspaceView(
    "/ws",
    hosts.map((id) => ({ id })),
    revision,
  );

beforeEach(() => {
  shell = fakeShell();
  // What the window reads as it starts: nothing to show.
  for (const list of [
    "config_backed_up",
    "data_notices",
    "jobs_live",
    "script_session_grants",
    "script_session_questions",
    "session_windows_list",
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
  shell.answer("layout_reset", () => layout(1, {}));
  shell.answer("workspace_restore", () => null);
});

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  setActiveTransfers("old", 0);
  setActiveTransfers("r2", 0);
  setWorkspace(null);
});

/** The main window with the Files tabs of `old`, a host deleted since, and
 * of `r2`, both with transfers. */
async function show() {
  shown = mount(App, { target: document.body });
  await settle();
  setWorkspace(workspace(1, ["r1", "r2"]));
  await settle();
  await shell.emit("layout-changed", layout(2, { 1: "old", 2: "r2" }));
  setActiveTransfers("old", 1);
  setActiveTransfers("r2", 1);
  await settle();
  flushSync();
}

const question = () =>
  document.body.querySelector<HTMLElement>("[data-confirm-close]");

async function closeTab(tab: number) {
  document.body
    .querySelector<HTMLButtonElement>(`[data-tab='${tab}'] [data-tab-close]`)!
    .click();
  await settle();
  flushSync();
}

/** Renames r1 to `old`, as in the tree: the core closes the tab of the host
 * that had the name. */
async function renameToTheDeletedOne() {
  shell.answer("host_rename", () => ({
    workspace: workspace(2, ["old", "r2"]),
    result: "old",
    moved: [{ from: "r1", to: "old" }],
    notRewritten: [],
    left: [],
  }));
  shell.answer("layout_edit", () => ({
    layout: layout(3, { 2: "r2" }),
    created: null,
  }));
  await renameTo(rootAt("/ws"), { kind: "host", id: "r1" }, "old");
  await settle();
  flushSync();
  const edits = shell.called("layout_edit").map((call) => call.args.edit);
  expect(edits).toContainEqual({
    kind: "moveFiles",
    moves: [{ from: "r1", to: "old" }],
  });
}

test("the question goes with a Files tab that a rename closes", async () => {
  await show();
  await closeTab(1);
  expect(question()?.textContent).toContain("old");

  await renameToTheDeletedOne();

  expect(question()).toBeNull();
});

test("the question stays while its Files tab does", async () => {
  await show();
  await closeTab(2);

  await renameToTheDeletedOne();

  expect(question()?.textContent).toContain("r2");
});

test("a login question that waits in a Files tab has the keyboard once you go there (#653)", async () => {
  shell.answer("files_open", () => shell.called("files_open").length);
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shown = mount(App, { target: document.body });
  await settle();
  setWorkspace(workspace(1, ["r1", "r2"]));
  await settle();
  await shell.emit("layout-changed", twoFilesTabs(2, 2));
  await settle();
  flushSync();
  await checkWaitingLogins(shell);
});
