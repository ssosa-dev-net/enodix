// Closing the main window right after two edits: the second goes to the
// shell once the first is written, so the window waits for it (#494). The
// shell writes what it has been sent before the app ends. Also the question
// about a form that is not saved, as the window or only its tab closes.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test } from "vitest";
import App from "./App.svelte";
import Platforms from "./lib/Platforms.svelte";
import { inventory, saveHost, setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { changePreferences, preferences } from "./lib/preferences.svelte";
import { fakeShell, pending, settle, type Pending } from "./test/shell";
import { rootAt, workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

let shown: ReturnType<typeof mount> | null = null;
/** The preferences the core has at first. */
const DEFAULTS = { ...preferences.current };

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  inventory.editError = null;
  preferences.current = DEFAULTS;
  setWorkspace(null);
});

/** The app with a workspace of one host, whose saves are written when the
 * test says so, and a tab showing `view`, if given. */
async function opened(view: string | null = null) {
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
  shell.answer("preferences_get", () => ({ ...DEFAULTS }));
  shell.answer("job_runs", () => ({ runs: [], damaged: [] }));
  shell.answer("session_windows_live", () => 0);
  shell.answer("session_windows_files", () => ({ transfers: 0, edits: 0 }));
  shell.answer(
    "layout_reset",
    () =>
      ({
        root: {
          kind: "pane",
          id: 1,
          tabs: view ? [1] : [],
          active: view ? 1 : null,
        },
        activePane: 1,
        group: [],
        groupSize: 0,
        groupRevision: 0,
        kinds: view ? { "1": { kind: "view", view, subject: null } } : {},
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

test("why the window stays open is said, also once a later edit worked", async () => {
  const { shell, writes, written } = await opened();
  preferences.current = { ...preferences.current, sideView: "jobs" };
  void saveHost(rootAt("/ws"), "r1", { address: "10.0.0.2" });
  void saveHost(rootAt("/ws"), "r1", { description: "the new one" });
  await shell.emit("tauri://close-requested", null);
  await settle();
  writes[0]!.reject("r1.yaml is read only");
  await settle();
  writes[1]!.resolve(written(2));
  await settle();
  flushSync();
  expect(shell.called("main_window_close")).toEqual([]);
  expect(document.querySelector("[data-edit-error]")?.textContent).toContain(
    "r1.yaml is read only",
  );
});

test("a failed edit is told where neither view that shows it is up", async () => {
  await opened();
  const notice = () => document.querySelector("[data-edit-error]");
  const showing = (now: Partial<typeof DEFAULTS>) => {
    preferences.current = { ...DEFAULTS, ...now };
    flushSync();
  };
  inventory.editError = "r1.yaml is read only";
  for (const sideView of ["hosts", "snippets"] as const) {
    showing({ sideView });
    expect(notice(), sideView).toBeNull();
    expect(
      document.querySelector("[data-side-view] [role=alert]")?.textContent,
    ).toContain("read only");
    showing({ sideView, leftPanelHidden: true });
    expect(notice(), sideView).not.toBeNull();
  }
  showing({ sideView: "jobs" });
  expect(notice()!.textContent).toContain("r1.yaml is read only");
  notice()!.querySelector("button")!.click();
  flushSync();
  expect(notice()).toBeNull();
  expect(inventory.editError).toBeNull();
});

describe.each([
  {
    view: "platforms",
    add: "[data-platform-action=new]",
    field: "[name=platform-name]",
    form: "the form for a new platform",
  },
  {
    view: "highlights",
    add: "[data-rule=new]",
    field: "[name=rule-name]",
    form: "the form for a new highlight rule",
  },
])("closing only the tab of $view", ({ view, add, field, form }) => {
  const find = <T extends HTMLElement>(selector: string) =>
    document.querySelector<T>(selector);
  const closed = (shell: Awaited<ReturnType<typeof opened>>["shell"]) =>
    shell
      .called("layout_edit")
      .filter(({ args }) => (args.edit as { kind: string }).kind === "closeTab")
      .length;

  async function withForm() {
    const { shell } = await opened(view);
    shell.answer("layout_edit", () => pending<never>().promise);
    await expect.poll(() => find(add), { timeout: 10_000 }).not.toBeNull();
    find(add)!.click();
    flushSync();
    return shell;
  }
  async function closeTab() {
    const button = find("[data-tab-bar] [data-tab] button[aria-label^=Close]")!;
    // As a click does.
    button.focus();
    button.click();
    await settle();
    flushSync();
  }
  function type(text: string) {
    const input = find<HTMLInputElement>(field)!;
    input.focus();
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
  }

  test("asks about what was typed", async () => {
    const shell = await withForm();
    type("mine");
    await closeTab();
    expect(closed(shell)).toBe(0);
    expect(find("[data-confirm-close]")!.textContent).toContain(
      `Close ${form}?`,
    );
    const cancel = find("[data-confirm=cancel]")!;
    expect(document.activeElement).toBe(cancel);
    cancel.click();
    await settle();
    flushSync();
    expect(find("[data-confirm-close]")).toBeNull();
    expect(document.activeElement).toBe(find(field));
    expect(find<HTMLInputElement>(field)!.value).toBe("mine");

    await closeTab();
    find("[data-confirm=close]")!.click();
    await settle();
    expect(closed(shell)).toBe(1);
  });

  test("from the tab's menu too, and Cancel gives the keyboard back", async () => {
    const shell = await withForm();
    type("mine");
    find("[data-tab-bar] [data-tab]")!.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    );
    await settle();
    flushSync();
    const item = find("[data-session-action=close-tab]")!;
    item.focus();
    item.click();
    await settle();
    flushSync();
    expect(closed(shell)).toBe(0);
    find("[data-confirm=cancel]")!.click();
    await settle();
    flushSync();
    expect(document.activeElement).toBe(find(field));
  });

  test("the question goes once a save under way has ended", async () => {
    await withForm();
    type("mine");
    await closeTab();
    expect(find("[data-confirm-close]")).not.toBeNull();
    // Escape in the form drops it, as a save that ends does.
    find(field)!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    await settle();
    flushSync();
    expect(find("[data-confirm-close]")).toBeNull();
  });

  test("closes at once with nothing typed", async () => {
    const shell = await withForm();
    await closeTab();
    expect(find("[data-confirm-close]")).toBeNull();
    expect(closed(shell)).toBe(1);
  });

  test("the question goes with the workspace the form is for", async () => {
    await withForm();
    type("mine");
    await closeTab();
    setWorkspace(workspaceView("/other", []));
    await settle();
    flushSync();
    expect(find("[data-confirm-close]")).toBeNull();
  });
});
