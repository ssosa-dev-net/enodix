// The restored tabs of a session window (#233): a kept layout brings the
// window back with its tabs closed; each connects from its own button, or all
// but the production hosts at once, and the page opens only what the core
// released.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import SessionWindow from "./SessionWindow.svelte";
import { setWorkspace } from "./lib/inventory.svelte";
import type { ClosedTabs, Layout, TabId } from "./lib/layout";
import { preferences } from "./lib/preferences.svelte";
import {
  fakeShell,
  opened,
  pending,
  sessionEvents,
  settle,
  type FakeShell,
  type SessionChannels,
} from "./test/shell";
import { rootAt, workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

let shell: FakeShell;
/** The preferences the core has. */
const DEFAULTS = { ...preferences.current };
let shown: ReturnType<typeof mount> | null = null;

/** One pane of the session tabs `tabs`, showing `active`. */
function layout(revision: number, tabs: TabId[], active = tabs[0]): Layout {
  return {
    root: { kind: "pane", id: 1, tabs, active: active ?? null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      tabs.map((tab) => [String(tab), { kind: "session" }]),
    ),
    labels: {},
    revision,
  } as Layout;
}

const saved = (host: string) => ({
  kind: "host" as const,
  host: `${host}.yaml`,
  protocol: "own" as const,
  name: host,
});

/** Closed tabs for r1 (tab 2) and the production host r2 (tab 3). */
const CLOSED: ClosedTabs = {
  workspace: rootAt("/ws"),
  tabs: [
    { tab: 2, saved: saved("r1"), production: false },
    { tab: 3, saved: saved("r2"), production: true },
  ],
  released: [],
  together: null,
};

function workspace(production = "r2") {
  const view = workspaceView("/ws", [
    { id: "r1.yaml", name: "r1" },
    { id: `${production}.yaml`, name: production },
  ]);
  view.host_safety = {
    [`${production}.yaml`]: {
      environment: "production",
      lineDelayMs: 0,
      waitPromptSecs: 0,
      encoding: "utf-8",
    },
  } as unknown as typeof view.host_safety;
  return view;
}

beforeEach(() => {
  shell = fakeShell("session-1");
  shell.answer("app_name", () => "enodix");
  preferences.current = DEFAULTS;
  shell.answer("preferences_get", () => ({ ...DEFAULTS }));
  shell.answer("workspace_current", () => workspace());
  shell.answer("session_windows_list", () => []);
  shell.answer("session_buttons", () => []);
  shell.answer("session_open", () => opened(7));
  shell.answer("layout_edit", (args) => ({
    layout: layout(2, [2, 3], (args.edit as { tab?: TabId }).tab),
    created: null,
  }));
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  setWorkspace(null);
});

async function settled() {
  for (let turn = 0; turn < 3; turn += 1) {
    await settle();
    flushSync();
  }
}

async function show(closed: ClosedTabs = CLOSED) {
  shell.answer("session_window_take", () => ({
    sessions: [],
    closed,
    layout: layout(1, [2, 3]),
  }));
  shown = mount(SessionWindow, { target: document.body });
  await settled();
}

const find = <T extends HTMLElement>(selector: string) =>
  document.body.querySelector<T>(selector);
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim();
const opens = () =>
  shell
    .called("session_open")
    .map(({ args }) => ({ ...args, id: (args.target as { id: string }).id }));

async function click(selector: string) {
  const button = find(selector);
  expect(button, selector).not.toBeNull();
  button!.click();
  await settled();
}

test("the window opens with its tabs closed and connects nothing", async () => {
  await show();

  expect(opens()).toEqual([]);
  expect(shell.called("layout_connect_restored")).toHaveLength(0);
  expect(document.querySelectorAll("[data-closed-tab]")).toHaveLength(2);
  expect(text('[data-tab="3"] [data-closed-connect]')).toBe(
    "Connect r2 (production)",
  );
  expect(text("[data-closed-tabs]")).toContain("2 tabs are closed.");
  expect(text("[data-closed-tabs]")).toContain("1 production host connects");
  // Named by the tab it shows, though it has no session.
  expect(document.title).toBe("r1 - enodix");
});

test("Connect all opens what the core released, as one lot", async () => {
  await show();
  shell.answer("layout_connect_restored", () => ({
    released: [2],
    leftProduction: 1,
  }));

  await click("[data-connect-all]");

  expect(
    shell.called("layout_connect_restored").map(({ args }) => args),
  ).toEqual([{ workspace: "/ws", restored: [2, 3], named: null }]);
  expect(opens()).toMatchObject([{ tab: 2, id: "r1.yaml", restored: true }]);
  expect(opens()[0]).toHaveProperty("together", expect.any(Number));
  // The production host's tab waits for its own button.
  expect(document.querySelectorAll("[data-closed-tab]")).toHaveLength(1);
  expect(find("[data-connect-all]")).toBeNull();
});

test("a production host connects from its own button, named alone", async () => {
  await show();
  shell.answer("layout_connect_restored", () => ({
    released: [3],
    leftProduction: 0,
  }));

  await click('[data-tab="3"] [data-closed-connect]');

  expect(
    shell.called("layout_connect_restored").map(({ args }) => args),
  ).toEqual([
    { workspace: "/ws", restored: [3], named: { tab: 3, production: true } },
  ]);
  expect(opens()).toMatchObject([
    { tab: 3, id: "r2.yaml", restored: true, together: null },
  ]);
});

test("a tab the core did not release stays closed and shows as production", async () => {
  await show({
    ...CLOSED,
    tabs: CLOSED.tabs.map((tab) => ({ ...tab, production: false })),
  });
  expect(text("[data-connect-all]")).toBe("Connect all (2)");
  shell.answer("layout_connect_restored", () => ({
    released: [],
    leftProduction: 2,
  }));

  await click("[data-connect-all]");

  expect(opens()).toEqual([]);
  expect(find("[data-connect-all]")).toBeNull();
  expect(text("[data-closed-tabs]")).toContain("2 production hosts connect");
});

test("a host marked production in the main window meanwhile is named before it connects", async () => {
  await show();
  // An edit made in the app is not told to this window.
  const edited = workspace();
  edited.host_safety["r1.yaml"] = edited.host_safety["r2.yaml"];
  shell.answer("workspace_current", () => edited);
  shell.answer("layout_connect_restored", () => ({
    released: [],
    leftProduction: 1,
  }));
  const button = '[data-tab="2"] [data-closed-connect]';
  expect(text(button)).toBe("Connect");
  find(button)!.focus();

  await click(button);

  const calls = () => shell.called("layout_connect_restored");
  expect(calls()[0].args.named).toEqual({ tab: 2, production: false });
  expect(opens()).toEqual([]);
  expect(text(button)).toBe("Connect r1 (production)");
  expect(find('[data-tab="2"] [data-closed-tab]')?.dataset.environment).toBe(
    "production",
  );

  // Nor does the next Enter land on it.
  expect(document.activeElement).not.toBe(find(button));

  // The second press of a double click is not the press of that button.
  shell.answer("layout_connect_restored", () => ({
    released: [2],
    leftProduction: 0,
  }));
  find(button)!.dispatchEvent(
    new MouseEvent("click", { bubbles: true, detail: 2 }),
  );
  await settled();
  expect(calls()).toHaveLength(1);
  await click(button);
  expect(calls()[1].args.named).toEqual({ tab: 2, production: true });
  expect(opens()).toMatchObject([{ tab: 2, id: "r1.yaml" }]);
});

test("the palette does not give the keyboard back to a button that now names production", async () => {
  await show();
  const button = '[data-tab="2"] [data-closed-connect]';
  find(button)!.focus();
  // The palette reads the workspace again as it opens.
  const edited = workspace();
  edited.host_safety["r1.yaml"] = edited.host_safety["r2.yaml"];
  shell.answer("workspace_current", () => edited);
  const press = (key: string, code: string, ctrlKey: boolean) =>
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", {
        key,
        code,
        ctrlKey,
        bubbles: true,
        cancelable: true,
      }),
    );
  press("k", "KeyK", true);
  await settled();
  expect(find('[name="palette-query"]')).toBe(document.activeElement);
  expect(text(button)).toBe("Connect r1 (production)");

  press("Escape", "Escape", false);
  await settled();
  expect(document.activeElement).not.toBe(find(button));
});

test("the closed tabs are said in a row of the window, not over the panes", async () => {
  await show();
  const row = find("[data-closed-tabs]")!;
  expect(row.closest("[data-bottom-notices]")).toBeNull();
  expect(row.classList.contains("row")).toBe(true);
});

test("the tabs that connect at once are those the core released", async () => {
  await show({ ...CLOSED, released: [2], together: 1234 });

  expect(shell.called("layout_connect_restored")).toHaveLength(0);
  expect(opens()).toMatchObject([
    { tab: 2, id: "r1.yaml", restored: true, together: 1234 },
  ]);
  expect(document.querySelectorAll("[data-closed-tab]")).toHaveLength(1);
});

test("a closed tab follows its host when that is renamed", async () => {
  await show();

  await shell.emit("hosts-moved", {
    workspace: workspace("core2"),
    moves: [{ from: "r2.yaml", to: "core2.yaml" }],
    layout: null,
  });
  await settled();

  expect(text('[data-tab="3"] [data-closed-connect]')).toBe(
    "Connect core2 (production)",
  );
  shell.answer("layout_connect_restored", () => ({
    released: [3],
    leftProduction: 0,
  }));
  await click('[data-tab="3"] [data-closed-connect]');
  expect(opens()).toMatchObject([{ tab: 3, id: "core2.yaml", name: "core2" }]);
});

test("closing a window of closed tabs asks nothing", async () => {
  await show();
  await shell.emit("tauri://close-requested", null);
  await settled();
  expect(shell.called("session_window_close")).toHaveLength(1);
});

test("closing the window asks about the session connected, not the closed tabs", async () => {
  await show();
  shell.answer("layout_connect_restored", () => ({
    released: [2],
    leftProduction: 0,
  }));
  await click('[data-tab="2"] [data-closed-connect]');
  const [open] = shell.called("session_open");
  sessionEvents(open.args as unknown as SessionChannels).connected();
  await settled();
  await shell.emit("tauri://close-requested", null);
  await settled();
  const asked = text("[data-confirm-close-window]");
  expect(asked).toContain("r1");
  expect(asked).not.toContain("r2");
  expect(shell.called("session_window_close")).toHaveLength(0);
});

test("a tab opened from the palette is described, for the layout kept", async () => {
  await show();
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("workspace_search", () => ({
    total: 1,
    hits: [{ id: "r1.yaml", name: "r1", address: "10.0.0.1", matches: [] }],
  }));
  shell.calls.length = 0;
  window.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "k",
      code: "KeyK",
      ctrlKey: true,
      bubbles: true,
    }),
  );
  await settled();
  await click('[data-index="0"]');

  const edits = shell.called("layout_edit").map(({ args }) => args.edit);
  expect(edits).toContainEqual({
    kind: "openTab",
    workspace: "/ws",
    saved: { kind: "host", host: "r1.yaml", protocol: "own", name: "r1" },
  });
});

test("Connect all leaves the keyboard where the user put it meanwhile", async () => {
  await show();
  const released = pending<unknown>();
  shell.answer("layout_connect_restored", () => released.promise);
  await click("[data-connect-all]");
  const field = document.body.appendChild(document.createElement("input"));
  field.focus();
  released.resolve({ released: [2], leftProduction: 1 });
  await settled();
  sessionEvents(
    shell.called("session_open")[0].args as unknown as SessionChannels,
  ).connected();
  await settled();
  expect(document.activeElement).toBe(field);
  field.remove();
});

test("a closed tab dragged out of the window stays, and says why", async () => {
  Element.prototype.setPointerCapture = () => {};
  await show();
  const tab = find("[role=tab][data-tab='2']")!;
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
  expect(document.body.textContent).toContain(
    "The tab did not move: Not until it is connected.",
  );
});
