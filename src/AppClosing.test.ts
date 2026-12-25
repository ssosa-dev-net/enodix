// Closing the main window right after two edits: the second goes to the
// shell once the first is written, so the window waits for it (#494). The
// shell writes what it has been sent before the app ends.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import App from "./App.svelte";
import Platforms from "./lib/Platforms.svelte";
import { saveHost, setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { changePreferences, preferences } from "./lib/preferences.svelte";
import { fakeShell, pending, settle, type Pending } from "./test/shell";
import { rootAt, workspaceView } from "./test/workspace";

let shown: ReturnType<typeof mount> | null = null;

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  setWorkspace(null);
});

/** The app with a workspace of one host, whose saves are written when the
 * test says so. */
async function opened() {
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
  return { shell, writes, written };
}

test("the window closes once the last edit is written", async () => {
  const { shell, writes, written } = await opened();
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

test("the window closes once a changed preference is saved", async () => {
  const { shell } = await opened();
  const saving = pending<unknown>();
  shell.answer("preferences_save", () => saving.promise);
  void changePreferences({ theme: "dark" });
  await shell.emit("tauri://close-requested", null);
  await settle();
  expect(shell.called("preferences_save")).toHaveLength(1);
  expect(shell.called("main_window_close")).toEqual([]);

  saving.resolve({ ...preferences.current });
  await settle();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

// The question is the last word: "Cancel" keeps everything open, also while
// an edit is still being written.
test("it asks once the edits are written, and Cancel keeps it open", async () => {
  const { shell, writes, written } = await opened();
  shell.answer("session_windows_live", () => 1);
  const button = (answer: string) =>
    document.querySelector<HTMLButtonElement>(`[data-quit="${answer}"]`);

  void saveHost(rootAt("/ws"), "r1", { address: "10.0.0.2" });
  await shell.emit("tauri://close-requested", null);
  // Impatient: asked to close again while it waits. One question.
  await shell.emit("tauri://close-requested", null);
  await settle();
  expect(button("cancel")).toBeNull();

  writes[0]!.resolve(written(2));
  await settle();
  flushSync();
  expect(document.querySelectorAll('[data-quit="cancel"]')).toHaveLength(1);
  button("cancel")!.click();
  await settle();
  expect(button("cancel")).toBeNull();
  expect(shell.called("main_window_close")).toEqual([]);

  await shell.emit("tauri://close-requested", null);
  await settle();
  flushSync();
  button("close")!.click();
  await settle();
  expect(shell.called("main_window_close")).toHaveLength(1);
});

test("it asks about a form that is not saved", async () => {
  const { shell } = await opened();
  const target = document.body.appendChild(document.createElement("div"));
  const platforms = mount(Platforms, { target, props: { onclose() {} } });
  flushSync();
  target.querySelector<HTMLElement>("[data-platform-action=new]")!.click();
  flushSync();
  const name = target.querySelector<HTMLInputElement>("[name=platform-name]")!;
  name.value = "ios-xr";
  name.dispatchEvent(new Event("input", { bubbles: true }));

  await shell.emit("tauri://close-requested", null);
  await settle();
  flushSync();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(
    document
      .querySelector("[data-confirm-quit] p")!
      .textContent!.replace(/\s+/g, " "),
  ).toContain("The form for a new platform is not saved.");
  await unmount(platforms);
  target.remove();
});
