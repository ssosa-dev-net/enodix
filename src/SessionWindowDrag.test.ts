// Dragging a tab out of a session window (#209): the shell says what is under
// the pointer, and only then does the session leave, the way the tab's menu
// moves it. A drag that is called off, dropped back, refused or that fails
// leaves the session here.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import SessionWindow from "./SessionWindow.svelte";
import type { Layout, TabId } from "./lib/layout";
import { preferences } from "./lib/preferences.svelte";
import {
  fakeShell,
  opened,
  pending,
  settle,
  type FakeShell,
} from "./test/shell";

// jsdom lays nothing out, and has no pointer capture.
Element.prototype.scrollIntoView = () => {};
Element.prototype.setPointerCapture = () => {};

let shell: FakeShell;
const DEFAULTS = { ...preferences.current };
let shown: ReturnType<typeof mount> | null = null;

/** Two panes: pane 1 with `tabs`, pane 2 with tab 9. */
function layout(revision: number, tabs: TabId[]): Layout {
  return {
    root: {
      kind: "split",
      direction: "right",
      children: [
        { kind: "pane", id: 1, tabs, active: tabs[0] },
        { kind: "pane", id: 2, tabs: [9], active: 9 },
      ],
      shares: [0.5, 0.5],
    },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      [...tabs, 9].map((tab) => [String(tab), { kind: "session" }]),
    ),
    labels: {},
    revision,
  } as unknown as Layout;
}

const taken = (tab: TabId) => ({
  session: 100 + tab,
  tab,
  snapshot: `kept text of ${tab}`,
  record: { ...opened(1).record, name: `r${tab}` },
});

beforeEach(async () => {
  shell = fakeShell("session-1");
  preferences.current = DEFAULTS;
  shell.answer("app_name", () => "enodix");
  shell.answer("preferences_get", () => ({ ...DEFAULTS }));
  shell.answer("session_windows_list", () => []);
  shell.answer("workspace_current", () => null);
  shell.answer("session_buttons", () => []);
  shell.answer("session_attach", () => ({
    consumer: 1,
    offset: 0,
    encrypted: true,
    agentForwarded: false,
    transport: "ssh",
    state: { state: "connected" },
    algorithms: null,
    logFailure: null,
    backup: null,
    loginAnswered: null,
    sharedJumps: [],
  }));
  shell.answer("session_release", () => 0);
  shell.answer("session_window_take", () => ({
    sessions: [2, 3, 9].map(taken),
    closed: null,
    layout: layout(1, [2, 3]),
  }));
  shell.answer("layout_edit", () => ({
    layout: layout(1, [2, 3]),
    created: null,
  }));
  shown = mount(SessionWindow, { target: document.body });
  await settled();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
});

async function settled() {
  for (let turn = 0; turn < 4; turn += 1) {
    await settle();
    flushSync();
  }
}

const find = (selector: string) =>
  document.body.querySelector<HTMLElement>(selector);
const tabOf = (tab: TabId) => find(`[role=tab][data-tab="${tab}"]`)!;

function pointer(tab: TabId, type: string, clientX: number, clientY = 5) {
  tabOf(tab).dispatchEvent(
    new MouseEvent(type, { clientX, clientY, button: 0, bubbles: true }),
  );
  flushSync();
}

/** Presses `tab` and drags it to `x`, `y`, without letting go. */
function dragTo(tab: TabId, x: number, y = 5) {
  pointer(tab, "pointerdown", 10);
  pointer(tab, "pointermove", 40);
  pointer(tab, "pointermove", x, y);
}

/** Every command that lets go of a session or moves it. */
const moves = () =>
  shell.calls.filter(({ command }) =>
    [
      "session_release",
      "window_open_session",
      "session_dock",
      "layout_edit",
    ].includes(command),
  );

const FAR = innerWidth + 300;

test("dropped on another session window, the tab goes there, at that point", async () => {
  shell.answer("tab_drop", () => ({
    kind: "into",
    window: 4,
    at: { x: 70, y: 9 },
  }));
  shell.answer("window_open_session", () => layout(2, [3]));

  dragTo(2, FAR);
  await settled();
  expect(shell.called("tab_drag_over").at(-1)?.args).toEqual({
    x: FAR,
    y: 5,
    ratio: 1,
  });
  // Asked again while the pointer rests there: WebKitGTK says nothing of it.
  const asked = shell.called("tab_drag_over").length;
  await new Promise((resolve) => setTimeout(resolve, 250));
  expect(shell.called("tab_drag_over").length).toBeGreaterThan(asked);
  expect(moves()).toEqual([]);
  pointer(2, "pointerup", FAR);
  await settled();
  const done = shell.called("tab_drag_over").length;
  await new Promise((resolve) => setTimeout(resolve, 250));
  expect(shell.called("tab_drag_over")).toHaveLength(done);

  expect(shell.called("tab_drop").map(({ args }) => args)).toEqual([
    { tab: 2, x: FAR, y: 5, ratio: 1 },
  ]);
  expect(shell.called("window_open_session")).toHaveLength(1);
  const { args } = shell.called("window_open_session")[0];
  expect(args).toMatchObject({ tab: 2, id: 102, into: 4, at: { x: 70, y: 9 } });
  // With its screen.
  expect(args.snapshot).toContain("kept text of 2");
  expect(tabOf(2)).toBeNull();
});

test("dropped on the main window, the tab docks there", async () => {
  shell.answer("tab_drop", () => ({
    kind: "into",
    window: 0,
    at: { x: 500, y: 300 },
  }));
  shell.answer("session_dock", () => layout(2, [3]));

  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();

  expect(shell.called("session_dock").map(({ args }) => args)).toMatchObject([
    { tab: 2, id: 102, at: { x: 500, y: 300 } },
  ]);
  expect(shell.called("window_open_session")).toEqual([]);
});

test("dropped outside every window, the tab gets a window of its own there", async () => {
  shell.answer("tab_drop", () => ({
    kind: "newWindow",
    at: { x: 2500, y: 700 },
  }));
  shell.answer("window_open_session", () => layout(2, [3]));

  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();

  expect(shell.called("window_open_session")[0].args).toMatchObject({
    tab: 2,
    into: null,
    at: { x: 2500, y: 700 },
  });
});

test("Escape calls a drag off, untyped, and the release then does nothing", async () => {
  dragTo(2, FAR);
  await settled();
  const seen: string[] = [];
  const typed = (event: Event) => seen.push((event as KeyboardEvent).key);
  document.body.addEventListener("keydown", typed);
  document.body.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  document.body.removeEventListener("keydown", typed);
  pointer(2, "pointerup", FAR);
  tabOf(2).click();
  await settled();

  expect(seen).toEqual([]);
  expect(shell.called("tab_drag_left")).toHaveLength(1);
  expect(shell.called("tab_drop")).toEqual([]);
  expect(moves()).toEqual([]);

  // The next click on it is one again, and so is the next Escape.
  document.body.addEventListener("keydown", typed);
  document.body.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  document.body.removeEventListener("keydown", typed);
  expect(seen).toEqual(["Escape"]);
  tabOf(3).click();
  await settled();
  expect(moves().map(({ args }) => args.edit)).toEqual([
    { kind: "activate", tab: 3 },
  ]);
});

test("a drag that loses the pointer, or stays where it is, moves nothing", async () => {
  dragTo(2, FAR);
  await settled();
  tabOf(2).dispatchEvent(new Event("lostpointercapture"));
  pointer(2, "pointerup", FAR);
  await settled();
  expect(shell.called("tab_drag_left")).toHaveLength(1);
  expect(shell.called("tab_drop")).toEqual([]);

  shell.answer("tab_drop", () => ({ kind: "stays", at: null }));
  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();
  expect(shell.called("tab_drop")).toHaveLength(1);
  expect(moves()).toEqual([]);
  expect(find("[data-tab='2'].slot .terminal")).not.toBeNull();
});

test("a drag past the bar's edge still reorders the tabs", async () => {
  document.elementFromPoint = () => find('[data-tab-bar="1"]');
  dragTo(2, 60, -10);
  pointer(2, "pointerup", 60, -10);
  await settled();

  expect(shell.called("tab_drag_over")).toEqual([]);
  expect(shell.called("tab_drop")).toEqual([]);
  expect(moves().map(({ args }) => args.edit)).toMatchObject([
    { kind: "moveTab", tab: 2, pane: 1 },
  ]);
});

test("a move that fails keeps the session here and says why", async () => {
  shell.answer("tab_drop", () => ({
    kind: "into",
    window: 4,
    at: { x: 1, y: 1 },
  }));
  shell.answer("window_open_session", () => {
    throw "that session window is gone";
  });
  const attached = shell.called("session_attach").length;

  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();

  // Shown here again.
  expect(shell.called("session_attach")).toHaveLength(attached + 1);
  expect(tabOf(2)).not.toBeNull();
  expect(document.body.textContent).toContain("that session window is gone");
});

test("a session window's page shows where another window's tab would go", async () => {
  document.elementFromPoint = () => find('[data-tab-bar="2"]');
  await shell.emit("tab-drag-over", { x: 600, y: 8 });
  flushSync();
  const marked = () =>
    [...document.querySelectorAll<HTMLElement>(".bar.arriving")].map(
      (bar) => bar.dataset.pane,
    );
  expect(marked()).toEqual(["2"]);
  await shell.emit("tab-drag-over", null);
  flushSync();
  expect(marked()).toEqual([]);

  // The dragging window went without a word: the pointer is here again.
  await shell.emit("tab-drag-over", { x: 600, y: 8 });
  flushSync();
  window.dispatchEvent(new MouseEvent("pointermove"));
  flushSync();
  expect(marked()).toEqual([]);
});

test("a tab dropped here goes to the pane and place it was dropped at", async () => {
  const bar = find('[data-tab-bar="2"]')!;
  document.elementFromPoint = () => bar;
  tabOf(9).getBoundingClientRect = () => ({ left: 600, width: 100 }) as DOMRect;
  const answer = pending<unknown>();
  shell.answer("session_window_take_tab", () => answer.promise);

  await shell.emit("session-tab-arrived", { tab: 12, at: { x: 610, y: 8 } });
  await settled();
  expect(moves()).toEqual([]);
  answer.resolve({ session: taken(12), layout: layout(2, [2, 3, 12]) });
  await settled();

  expect(tabOf(12)).not.toBeNull();
  expect(moves().map(({ args }) => args.edit)).toEqual([
    { kind: "placeArrived", tab: 12, pane: 2, index: 0 },
  ]);

  // Moved by the menu: at the end of the active pane, as ever.
  shell.answer("session_window_take_tab", () => ({
    session: taken(13),
    layout: layout(3, [2, 3, 12, 13]),
  }));
  await shell.emit("session-tab-arrived", { tab: 13, at: null });
  await settled();
  expect(moves()).toHaveLength(1);
});

test("a drop the app cannot place keeps the session here and says why", async () => {
  shell.answer("tab_drop", () => {
    throw "the desktop has no pointer";
  });
  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();

  expect(moves()).toEqual([]);
  expect(tabOf(2)).not.toBeNull();
  expect(document.body.textContent).toContain(
    "The tab did not move: the desktop has no pointer",
  );
});

test("a tab dropped while another one moves stays and says why", async () => {
  shell.answer("tab_drop", () => ({
    kind: "into",
    window: 4,
    at: { x: 1, y: 1 },
  }));
  const answer = pending<Layout>();
  shell.answer("window_open_session", () => answer.promise);
  dragTo(2, FAR);
  pointer(2, "pointerup", FAR);
  await settled();
  dragTo(3, FAR);
  pointer(3, "pointerup", FAR);
  await settled();

  expect(shell.called("tab_drop")).toHaveLength(1);
  expect(document.body.textContent).toContain(
    "The tab did not move: Not while another one is moving.",
  );
  answer.resolve(layout(2, [3]));
  await settled();
  expect(tabOf(3)).not.toBeNull();
});

function key(key: string, code: string, shiftKey = false) {
  window.dispatchEvent(
    new KeyboardEvent("keydown", {
      key,
      code,
      shiftKey,
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    }),
  );
  return settled();
}

test("a shortcut is the letter the key prints, not its place", async () => {
  // Dvorak prints T where QWERTY has K, AZERTY prints Z where it has W.
  await key("t", "KeyK");
  expect(find("[name=palette-query]")).toBeNull();
  await key("Z", "KeyW", true);
  expect(find("[data-confirm-close]")).toBeNull();
  await key("k", "KeyV");
  expect(find("[name=palette-query]")).not.toBeNull();
});

test("the question about closing a tab goes with it, and the shortcuts work again", async () => {
  await key("W", "KeyW", true);
  expect(find("[data-confirm=cancel]")).not.toBeNull();
  await key("k", "KeyK");
  expect(find("[name=palette-query]")).toBeNull();

  await shell.emit("layout-changed", layout(5, [3]));
  await settled();
  expect(find("[data-confirm=cancel]")).toBeNull();
  await key("k", "KeyK");
  expect(find("[name=palette-query]")).not.toBeNull();
});

test("sessions given up before one that fails to leave are taken back", async () => {
  shell.answer("session_release", ({ id }) => {
    if (id === 103) throw "the relay is gone";
    return 0;
  });
  const attached = () =>
    shell.called("session_attach").filter(({ args }) => args.id === 102).length;
  const before = attached();
  tabOf(2).dispatchEvent(
    new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
  );
  await settled();
  find("[data-session-action=dock-all]")!.click();
  await settled();
  expect(shell.called("session_dock_all")).toEqual([]);
  expect(attached()).toBe(before + 1);
  expect(document.body.textContent).toContain("the relay is gone");
});
