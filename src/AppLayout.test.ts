// Opening a kept layout replaces the main window's tabs (#104): what they
// would lose is asked about first, as on a switch of workspace (#538).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import App from "./App.svelte";
import { setActiveTransfers, setUnsavedEdit } from "./lib/fileTransfers.svelte";
import { edit, hostsWithUnsaved, revertAll } from "./lib/hostDrafts.svelte";
import {
  inventory,
  renameHostOrSay,
  setWorkspace,
} from "./lib/inventory.svelte";
import { addDraft } from "./lib/jobTabs.svelte";
import type { Layout } from "./lib/layout";
import { changePreferences, preferences } from "./lib/preferences.svelte";
import {
  fakeShell,
  pending,
  opened,
  sessionEvents,
  settle,
  type FakeShell,
  type SessionChannels,
} from "./test/shell";
import { findHost } from "./lib/workspace";
import { rootAt, workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

const HOST = "r1.yaml";

/** A neighbour list with one device that the workspace lacks. */
const NEIGHBOURS = {
  hosts: [
    {
      id: HOST,
      name: "r1",
      answered: "2026-12-26T02:00:00Z",
      neighbours: 1,
      notes: [],
      failed: null,
    },
  ],
  links: [
    {
      host: HOST,
      localPort: "Gi1",
      device: "new1",
      port: "Gi2",
      portDescription: null,
      heard: ["lldp"],
    },
  ],
  devices: [
    {
      key: "new1",
      name: "new1",
      chassis: null,
      serial: null,
      hardware: null,
      description: null,
      addresses: ["10.0.0.9"],
      capabilities: [],
      platform: null,
      standing: { kind: "missing" },
    },
  ],
};

/** One pane with a view tab for each of `views`, from tab 1 on. */
function layout(
  revision: number,
  views: { view: string; subject: string | null }[],
): Layout {
  const tabs = views.map((_, at) => at + 1);
  return {
    root: { kind: "pane", id: 1, tabs, active: tabs[0] ?? null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      views.map((shows, at) => [String(at + 1), { kind: "view", ...shows }]),
    ),
    labels: {},
    revision,
  } as unknown as Layout;
}

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;
/** The preferences the core has at first. */
const DEFAULTS = { ...preferences.current };

beforeEach(() => {
  shell = fakeShell();
  // What the window reads as it starts: nothing to show.
  for (const list of [
    "config_backed_up",
    "data_notices",
    "jobs_live",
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
  // A focus activates its pane: the layout shown stays.
  shell.answer("layout_edit", () => ({ layout: layout(0, []), created: null }));
  shell.answer("layout_names", () => ["Core"]);
  shell.answer("layout_restore", () => ({
    layout: layout(9, []),
    tabs: [],
    released: [],
    together: null,
    dropped: 0,
    windows: [],
  }));
  // Files of a session window stay open: no reason to ask.
  shell.answer("session_windows_files", () => ({ transfers: 3, edits: 3 }));
});

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  setActiveTransfers(HOST, 0);
  setUnsavedEdit(HOST, false);
  revertAll();
  inventory.editError = null;
  preferences.current = DEFAULTS;
  setWorkspace(null);
});

async function settled() {
  for (let turn = 0; turn < 3; turn += 1) {
    await settle();
    flushSync();
  }
}

/** The main window with a tab for each of `views`. */
async function start(...views: { view: string; subject: string | null }[]) {
  shell.answer("layout_reset", () => layout(1, views));
  shown = mount(App, { target: document.body });
  await settled();
}

const find = <T extends HTMLElement>(selector: string) =>
  document.body.querySelector<T>(selector);

async function click(selector: string) {
  const button = find(selector);
  expect(button, selector).not.toBeNull();
  button!.click();
  await settled();
}

/** Chooses "Open layout: Core" in the command palette. */
async function openLayout() {
  window.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "k",
      code: "KeyK",
      ctrlKey: true,
      bubbles: true,
    }),
  );
  await settled();
  const query = find<HTMLInputElement>("[name=palette-query]")!;
  query.value = "Open layout";
  query.dispatchEvent(new Event("input", { bubbles: true }));
  await settled();
  await click('[data-palette-command="layout-open-Core"]');
}

function type(selector: string, value: string) {
  const field = find<HTMLInputElement>(selector)!;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

const restores = () => shell.called("layout_restore").length;
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim();
/** The buttons of the question `selector`, in order. */
const buttons = (selector: string) =>
  [...document.body.querySelectorAll(`${selector} button`)].map((button) =>
    button.textContent?.trim(),
  );

test("with nothing to lose a layout opens at once", async () => {
  await start();

  await openLayout();

  expect(shell.called("layout_restore").map((call) => call.args)).toEqual([
    { workspace: "/ws", source: { kind: "named", name: "Core" } },
  ]);
});

/** Starts with a new snippet whose text is not saved. */
async function startWithSnippet() {
  await start({ view: "snippet", subject: null });
  await expect
    .poll(() => find("[data-view=snippet] textarea"), { timeout: 10_000 })
    .not.toBeNull();
  const area = find<HTMLTextAreaElement>("[data-view=snippet] textarea")!;
  area.value = "show version";
  area.dispatchEvent(new Event("input", { bubbles: true }));
  await settled();
}

test("an unsaved snippet is asked about: Cancel keeps it, Discard opens the layout", async () => {
  await startWithSnippet();

  await openLayout();
  expect(text("[data-confirm-unsaved]")).toContain(
    "Save them before opening the layout, or discard them?",
  );
  expect(buttons("[data-confirm-unsaved]")[0]).toBe("Cancel");
  await click("[data-unsaved=cancel]");
  expect(restores()).toBe(0);
  expect(find<HTMLTextAreaElement>("[data-view=snippet] textarea")!.value).toBe(
    "show version",
  );

  await openLayout();
  await click("[data-unsaved=discard]");
  expect(restores()).toBe(1);
  expect(find("[data-view=snippet]")).toBeNull();
});

test("text not saved in the file editor is asked about", async () => {
  await start();
  setUnsavedEdit(HOST, true);

  await openLayout();
  expect(text("[data-confirm-layout]")).toContain(
    "Open the layout Core? 1 file open in an editor has unsaved changes; " +
      "opening the layout closes those tabs and drops the text.",
  );
  expect(buttons("[data-confirm-layout]")).toEqual(["Cancel", "Open layout"]);
  expect(document.activeElement).toBe(find("[data-layout-confirm=cancel]"));
  await click("[data-layout-confirm=cancel]");
  expect(find("[data-confirm-layout]")).toBeNull();
  expect(restores()).toBe(0);

  await openLayout();
  await click("[data-layout-confirm=open]");
  expect(find("[data-confirm-layout]")).toBeNull();
  expect(restores()).toBe(1);
});

test.each([
  {
    view: "platforms",
    add: "[data-platform-action=new]",
    field: "[name=platform-name]",
    form: "The form for a new platform",
  },
  {
    view: "highlights",
    add: "[data-rule=new]",
    field: "[name=rule-name]",
    form: "The form for a new highlight rule",
  },
  {
    view: "neighbours",
    add: "[data-neighbours=choose]",
    field: "[name=neighbour-name]",
    form: "The form for the neighbours to add as hosts",
  },
])(
  "a form not saved in the $view tab is asked about",
  async ({ view, add, field, form }) => {
    shell.answer("platforms_list", () => ({ platforms: [], problems: [] }));
    shell.answer("neighbours_list", () => NEIGHBOURS);
    shell.answer("neighbours_add_plan", () => new Promise(() => {}));
    await start({ view, subject: null });
    await expect.poll(() => find(add), { timeout: 10_000 }).not.toBeNull();
    if (view === "neighbours") await click("[data-neighbour-tick=new1]");
    await click(add);
    const name = find<HTMLInputElement>(field)!;
    name.value = "mine";
    name.dispatchEvent(new Event("input", { bubbles: true }));
    await settled();

    // Closing the tab asks too, and Cancel keeps what was typed.
    await click('[data-tab-bar] [data-tab="1"] [data-tab-close]');
    expect(text("[data-confirm-close]")).toContain(
      `Close ${form.replace("The", "the")}?`,
    );
    await click("[data-confirm-close] [data-confirm=cancel]");
    expect(find("[data-confirm-close]")).toBeNull();
    expect(find<HTMLInputElement>(field)!.value).toBe("mine");

    await openLayout();
    expect(text("[data-confirm-layout]")).toContain(
      `${form} is not saved; opening the layout closes its tab and drops ` +
        "what you typed.",
    );
    await click("[data-layout-confirm=cancel]");
    expect(restores()).toBe(0);
    expect(find<HTMLInputElement>(field)!.value).toBe("mine");

    await openLayout();
    await click("[data-layout-confirm=open]");
    expect(restores()).toBe(1);
    expect(find(field)).toBeNull();
  },
);

test("an import past its file is asked about, one on its file is not", async () => {
  shell.answer("csv_import_read", () => ({
    separator: "comma",
    headers: ["name"],
    rows: 1,
    sample: [["r9"]],
    suggested: [{ kind: "field", field: "name" }],
  }));
  await start({ view: "csv-import", subject: null });
  const path = "[name=csv-file]";
  await expect.poll(() => find(path), { timeout: 10_000 }).not.toBeNull();
  type(path, "/tmp/hosts.csv");
  await settled();
  await openLayout();
  expect(find("[data-confirm-layout]")).toBeNull();
  expect(restores()).toBe(1);
});

test("a mapping made for a CSV file is asked about", async () => {
  shell.answer("csv_import_read", () => ({
    separator: "comma",
    headers: ["name"],
    rows: 1,
    sample: [["r9"]],
    suggested: [{ kind: "field", field: "name" }],
  }));
  await start({ view: "csv-import", subject: null });
  const path = "[name=csv-file]";
  await expect.poll(() => find(path), { timeout: 10_000 }).not.toBeNull();
  type(path, "/tmp/hosts.csv");
  await settled();
  find<HTMLInputElement>(path)!.form!.requestSubmit();
  await settled();
  expect(find("[data-view=csv-import]")!.dataset.step).toBe("map");

  await openLayout();
  expect(text("[data-confirm-layout]")).toContain(
    "What you chose for the import from CSV is not saved; opening the layout " +
      "closes its tab and drops what you typed.",
  );
  await click("[data-layout-confirm=cancel]");
  expect(restores()).toBe(0);
  expect(find("[data-view=csv-import]")!.dataset.step).toBe("map");

  await openLayout();
  await click("[data-layout-confirm=open]");
  expect(restores()).toBe(1);
});

test("a job filled in and not started is asked about", async () => {
  const subject = addDraft({
    workspace: rootAt("/ws"),
    kind: "file",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: null,
  });
  await start({ view: "job", subject });
  const path = "[data-view=job] [name=job-file]";
  await expect.poll(() => find(path), { timeout: 10_000 }).not.toBeNull();
  type(path, "/images/new.bin");
  await settled();

  await openLayout();
  expect(text("[data-confirm-layout]")).toContain(
    "What you entered for the job “Send file to lab” is not saved; opening " +
      "the layout closes its tab and drops what you typed.",
  );
  await click("[data-layout-confirm=cancel]");
  expect(restores()).toBe(0);
  expect(find<HTMLInputElement>(path)!.value).toBe("/images/new.bin");
});

test("a layout that waits long says so until it opens", async () => {
  await start();
  const read = pending<null>();
  shell.answer("layout_read", () => read.promise);

  await openLayout();
  await expect
    .poll(() => text("[data-layout-waits]"), { timeout: 5_000 })
    .toContain("the changes under way, such as an import, are done");
  expect(restores()).toBe(0);

  read.resolve(null);
  await settled();
  expect(find("[data-layout-waits]")).toBeNull();
  expect(restores()).toBe(1);
});

test("running transfers are asked about", async () => {
  await start();
  setActiveTransfers(HOST, 2);

  await openLayout();
  expect(text("[data-confirm-layout]")).toContain(
    "2 transfers in Files tabs are running or waiting; opening the layout " +
      "closes those tabs and cancels them.",
  );
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  await settled();
  expect(find("[data-confirm-layout]")).toBeNull();
  expect(restores()).toBe(0);
});

test("discarded host edits go only once the layout opened", async () => {
  await start();
  setUnsavedEdit(HOST, true);
  edit(findHost(inventory.workspace!.tree, HOST)!, { address: "10.9.9.9" });
  await settled();

  // Discarded, then Cancel at the next question: still there.
  await openLayout();
  await click("[data-unsaved=discard]");
  await click("[data-layout-confirm=cancel]");
  expect(restores()).toBe(0);
  expect(hostsWithUnsaved()).toEqual([HOST]);

  // A layout that could not be opened replaced nothing.
  shell.answer("layout_restore", () => {
    throw "there is no layout named Core";
  });
  await openLayout();
  await click("[data-unsaved=discard]");
  await click("[data-layout-confirm=open]");
  expect(restores()).toBe(1);
  expect(hostsWithUnsaved()).toEqual([HOST]);
});

/** A session opens in a new tab, meanwhile, and connects. */
async function sessionStarts() {
  const { record, ...session } = opened(7);
  shell.answer("session_open", () => ({
    ...session,
    record: { ...record, host: HOST, workspace: "/ws" },
  }));
  shell.answer("layout_edit", () => ({
    layout: {
      ...layout(3, []),
      root: { kind: "pane", id: 1, tabs: [1], active: 1 },
      kinds: { "1": { kind: "session" } },
    },
    created: 1,
  }));
  await shell.emit("main-window-request", {
    kind: "systemSsh",
    reason: "the agent holds no key it takes",
    record: null,
    workspace: "/ws",
    host: HOST,
  });
  await settled();
  const [open] = shell.called("session_open");
  sessionEvents(open.args as unknown as SessionChannels).connected();
  await settled();
}

test("a session that starts while the question waits is not closed", async () => {
  await start();
  setActiveTransfers(HOST, 1);
  await openLayout();

  await sessionStarts();
  await click("[data-layout-confirm=open]");

  expect(restores()).toBe(0);
  expect(inventory.editError).toContain("Close the open sessions first");
});

test("nor one that starts while the layout is read from a slow disk (#494)", async () => {
  await start();
  const read = pending<void>();
  shell.answer("layout_read", () => read.promise);
  await openLayout();
  expect(shell.called("layout_read")[0].args).toEqual({
    workspace: "/ws",
    source: { kind: "named", name: "Core" },
  });

  await sessionStarts();
  read.resolve();
  await settled();

  expect(restores()).toBe(0);
  expect(inventory.editError).toContain("Close the open sessions first");
});

test("of two layouts picked while the disk is slow, the last one opens", async () => {
  await start();
  const reads = [pending<void>(), pending<void>()];
  shell.answer(
    "layout_read",
    () => reads[shell.called("layout_read").length - 1].promise,
  );
  await openLayout();
  await openLayout();
  expect(shell.called("layout_read")).toHaveLength(2);

  reads[1].resolve();
  await settled();
  expect(restores()).toBe(1);
  // The first comes to nothing, however it ends.
  reads[0].reject("there is no layout named Core");
  await settled();
  expect(restores()).toBe(1);
  expect(inventory.editError).toBeNull();
});

test("a changed preference is saved before a layout opens", async () => {
  await start();
  const saving = pending<unknown>();
  shell.answer("preferences_save", () => saving.promise);
  const changed = changePreferences({ reconnectRestoredTabs: false } as never);
  await openLayout();
  expect(shell.called("layout_read")).toHaveLength(1);
  expect(restores()).toBe(0);

  saving.reject("the file cannot be written");
  await changed;
  await settled();
  expect(restores()).toBe(1);
});

test("a layout that cannot be read asks nothing and replaces nothing", async () => {
  await start();
  setActiveTransfers(HOST, 1);
  shell.answer("layout_read", () => {
    throw "there is no layout named Core";
  });
  await openLayout();

  expect(find("[data-layout-confirm=open]")).toBeNull();
  expect(restores()).toBe(0);
  expect(inventory.editError).toBe(
    "The layout could not be opened: there is no layout named Core",
  );
});

/** The main window's one closed tab, for the host `HOST`. */
const CLOSED = {
  layout: {
    ...layout(9, []),
    root: { kind: "pane", id: 1, tabs: [5], active: 5 },
    kinds: { "5": { kind: "session" } },
  },
  tabs: [
    {
      tab: 5,
      saved: { kind: "host", host: HOST, protocol: "own", name: "r1" },
      production: false,
    },
  ],
  released: [] as number[],
  together: null as number | null,
  dropped: 0,
  windows: [] as number[],
};

test("the session windows of a layout open after its own tabs, and why one could not is said", async () => {
  await start();
  shell.answer("layout_restore", () => ({ ...CLOSED, windows: [3, 4] }));
  shell.answer("layout_open_windows", () => {
    throw "the window could not be placed: no room";
  });

  await openLayout();

  expect(shell.called("layout_open_windows").map((call) => call.args)).toEqual([
    { windows: [3, 4] },
  ]);
  expect(inventory.editError).toContain("no room");
  expect(find("[data-closed-tab]")).not.toBeNull();
  expect(shell.called("session_open")).toHaveLength(0);
});

test("tabs that connect at once say when they were asked for as the session windows' do", async () => {
  await start();
  shell.answer("session_open", () => opened(7));
  shell.answer("layout_restore", () => ({
    ...CLOSED,
    released: [5],
    together: 1234,
  }));

  await openLayout();

  expect(shell.called("layout_open_windows")).toHaveLength(0);
  const [open] = shell.called("session_open");
  expect(open.args).toMatchObject({ tab: 5, restored: true, together: 1234 });
});

test("a closed tab connects to its host by the id it was renamed to", async () => {
  await start();
  shell.answer("session_open", () => opened(7));
  shell.answer("layout_restore", () => CLOSED);
  shell.answer("layout_connect_restored", () => ({
    released: [5],
    leftProduction: 0,
  }));
  await openLayout();

  shell.answer("host_rename", () => ({
    workspace: workspaceView("/ws", [{ id: "core.yaml", name: "core" }], 2),
    result: "core.yaml",
    moved: [{ from: HOST, to: "core.yaml" }],
    notRewritten: [],
    left: [],
  }));
  await renameHostOrSay(rootAt("/ws"), HOST, "core");
  await settled();
  expect(text("[data-closed-tab] .name")).toBe("core");
  await click("[data-closed-connect]");

  const [open] = shell.called("session_open");
  expect(open.args).toMatchObject({
    target: { kind: "host", id: "core.yaml" },
    name: "core",
  });
});

test("the closed tabs of a session window that died come here, still closed", async () => {
  await start();
  await shell.emit("closed-arrived", {
    closed: {
      workspace: "/ws",
      tabs: CLOSED.tabs,
      released: [],
      together: null,
    },
    layout: CLOSED.layout,
  });
  await settled();

  expect(find("[data-closed-tab]")).not.toBeNull();
  expect(find("[data-connect-all]")).not.toBeNull();
  expect(shell.called("session_open")).toHaveLength(0);
});

/** The main window's layout and closed tabs once tab 6 came to it too. */
function arrival(revision: number) {
  return {
    closed: {
      workspace: "/ws",
      tabs: [...CLOSED.tabs, { ...CLOSED.tabs[0], tab: 6 }],
      released: [],
      together: null,
    },
    layout: {
      ...CLOSED.layout,
      root: { kind: "pane", id: 1, tabs: [5, 6], active: 5 },
      kinds: { "5": { kind: "session" }, "6": { kind: "session" } },
      revision,
    },
  };
}

test("closed tabs that arrive before the answer to a restore stay", async () => {
  await start();
  shell.answer("layout_restore", async () => {
    await shell.emit("closed-arrived", arrival(10));
    return CLOSED;
  });

  await openLayout();
  await settled();

  expect(document.querySelectorAll('[role="tab"][data-tab]')).toHaveLength(2);
  expect(document.querySelectorAll("[data-closed-tab]")).toHaveLength(2);
  expect(text("[data-closed-tabs]")).toContain("2 tabs are closed");
});

test("closed tabs that arrive with an older layout are only those still there", async () => {
  await start();
  shell.answer("layout_restore", () => CLOSED);
  await openLayout();

  await shell.emit("closed-arrived", arrival(8));
  await settled();

  expect(text("[data-closed-tabs]")).toContain("1 tab is closed");
});

test("closed tabs that arrive leave the keys where they are", async () => {
  await start();
  const field = document.createElement("input");
  document.body.append(field);
  field.focus();

  await shell.emit("closed-arrived", arrival(10));
  await settled();

  expect(find("[data-closed-connect]")).not.toBeNull();
  expect(document.activeElement).toBe(field);
  field.remove();
});

test("a closed tab leaves the keyboard where the user put it meanwhile", async () => {
  await start();
  shell.answer("session_open", () => opened(7));
  shell.answer("layout_restore", () => CLOSED);
  const released = pending<unknown>();
  shell.answer("layout_connect_restored", () => released.promise);
  await openLayout();
  await click("[data-closed-connect]");
  const field = document.body.appendChild(document.createElement("input"));
  field.focus();
  released.resolve({ released: [5], leftProduction: 0 });
  await settled();
  sessionEvents(
    shell.called("session_open")[0].args as unknown as SessionChannels,
  ).connected();
  await settled();
  expect(document.activeElement).toBe(field);
  field.remove();
});

test("a view's tab dragged out of the main window stays, and says why", async () => {
  Element.prototype.setPointerCapture = () => {};
  await start({ view: "preferences", subject: null });
  const tab = find("[role=tab][data-tab='1']")!;
  const pointer = (type: string, clientX: number) =>
    tab.dispatchEvent(
      new MouseEvent(type, { clientX, clientY: 5, button: 0, bubbles: true }),
    );
  pointer("pointerdown", 10);
  pointer("pointermove", innerWidth + 300);
  await settled();
  expect(shell.called("tab_drag_over")).toEqual([]);
  pointer("pointerup", innerWidth + 300);
  await settled();

  expect(shell.called("tab_drop")).toEqual([]);
  expect(inventory.editError).toBe(
    "The tab did not move: Only a session's tab can go to another window.",
  );
});

test("a session's tab dropped on the main window goes where it was dropped", async () => {
  await start({ view: "preferences", subject: null });
  document.elementFromPoint = () => find('[data-tab-bar="1"]');
  const arrived = layout(2, [{ view: "preferences", subject: null }]);
  const root = arrived.root as { tabs: number[]; active: number };
  root.tabs.push(7);
  root.active = 7;
  arrived.kinds["7"] = { kind: "session" } as (typeof arrived.kinds)[string];
  const session = {
    tab: 7,
    session: 107,
    snapshot: "",
    record: null,
    layout: arrived,
  };
  await shell.emit("session-arrived", { ...session, at: { x: 0, y: 5 } });
  await settled();

  const placed = () =>
    shell
      .called("layout_edit")
      .map(({ args }) => args.edit as { kind: string })
      .filter(({ kind }) => kind === "placeArrived");
  expect(placed()).toMatchObject([{ tab: 7, pane: 1 }]);
  // Docked by its menu: where every docked tab goes.
  await shell.emit("session-arrived", { ...session, at: null });
  await settled();
  expect(placed()).toHaveLength(1);
});
