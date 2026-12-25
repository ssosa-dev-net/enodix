// Closing the main window right after two edits: the second goes to the
// shell once the first is written, so the window waits for it (#494). The
// shell writes what it has been sent before the app ends.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import App from "./App.svelte";
import { saveHost, setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { fakeShell, pending, settle, type Pending } from "./test/shell";
import { rootAt, workspaceView } from "./test/workspace";

let shown: ReturnType<typeof mount> | null = null;

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  setWorkspace(null);
});

test("the window closes once the last edit is written", async () => {
  const shell = fakeShell();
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
  shell.answer("session_windows_live", () => 0);
  shell.answer("session_windows_files", () => ({ transfers: 0, edits: 0 }));
  shell.answer(
    "layout_reset",
    () =>
      ({
        root: { kind: "pane", id: 1, tabs: [], active: null },
        activePane: 1,
        group: [],
        groupSize: 0,
        groupRevision: 0,
        kinds: {},
        labels: {},
        revision: 1,
      }) as unknown as Layout,
  );
  shell.answer("workspace_restore", () => workspaceView("/ws", [{ id: "r1" }]));
  const writes: Pending<unknown>[] = [];
  shell.answer("host_save", () => {
    const write = pending<unknown>();
    writes.push(write);
    return write.promise;
  });
  const written = (revision: number) => ({
    workspace: workspaceView("/ws", [{ id: "r1" }], revision),
    result: null,
  });
  shown = mount(App, { target: document.body });
  await settle();
  flushSync();

  void saveHost(rootAt("/ws"), "r1", { address: "10.0.0.2" });
  void saveHost(rootAt("/ws"), "r1", { description: "the new one" });
  await shell.emit("tauri://close-requested", null);
  await settle();
  expect(shell.called("host_save")).toHaveLength(1);
  expect(shell.called("main_window_close")).toEqual([]);

  writes[0]!.resolve(written(2));
  await settle();
  expect(shell.called("host_save")).toHaveLength(2);
  expect(shell.called("main_window_close")).toEqual([]);

  writes[1]!.resolve(written(3));
  await settle();
  expect(shell.called("main_window_close")).toHaveLength(1);
});
