// A tab's own name and its marks (#106): a double click renames in the bar,
// Enter keeps the name, Escape leaves it, an empty name gives the default
// back; a tab not shown that printed something or rang is marked; a pane
// with several tabs lists them all.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import PaneView, { type PaneHandlers, type TabInfo } from "./PaneView.svelte";
import type { LayoutNode } from "./layout";
import { reactiveProps } from "../test/reactive.svelte";

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => false,
    onResized: async () => () => {},
    onFocusChanged: async () => () => {},
  }),
}));

// jsdom lays nothing out and cannot scroll.
Element.prototype.scrollIntoView = () => {};

let component: ReturnType<typeof mount> | undefined;
afterEach(() => {
  if (component) unmount(component);
  component = undefined;
  document.body.innerHTML = "";
});

const info = (name: string, more: Partial<TabInfo> = {}): TabInfo => ({
  view: null,
  name,
  title: "admin@127.0.0.1:22",
  role: null,
  environment: null,
  state: "connected",
  member: false,
  unseen: null,
  renamed: false,
  ...more,
});

function pane(tabs: number[]): LayoutNode {
  return { kind: "pane", id: 1, tabs, active: tabs[0] ?? null };
}

function show(
  node: LayoutNode,
  infos: Record<number, TabInfo>,
  extra: Partial<PaneHandlers> = {},
) {
  const calls = {
    startRename: vi.fn(),
    rename: vi.fn(),
    tabList: vi.fn(),
    renaming: vi.fn(() => null as number | null),
  };
  const handlers = {
    body: () => () => {},
    tab: (tab: number) => infos[tab] ?? null,
    activate: vi.fn(),
    ...calls,
    ...extra,
  } as unknown as PaneHandlers;
  const props = reactiveProps({
    node,
    activePane: 1,
    several: false,
    handlers,
    connects: false,
  });
  component = mount(PaneView, { target: document.body, props });
  flushSync();
  return { calls, props };
}

const tabEl = (tab: number) =>
  document.querySelector<HTMLElement>(`[role=tab][data-tab="${tab}"]`)!;

describe("renaming a tab", () => {
  test("a double click on its name asks to rename it", () => {
    const { calls } = show(pane([1, 2]), {
      1: info("127.0.0.1"),
      2: info("x"),
    });
    // The tab itself is the target: a press on it captures the pointer.
    tabEl(1).dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(calls.startRename).toHaveBeenCalledWith(1);
    // Not a double click on its close button.
    tabEl(1)
      .querySelector("[data-tab-close]")!
      .dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(calls.startRename).toHaveBeenCalledTimes(1);
  });

  test("the field is where the name was; Enter keeps what was typed", () => {
    const { calls } = show(
      pane([1]),
      { 1: info("127.0.0.1") },
      { renaming: () => 1 },
    );
    const field =
      document.querySelector<HTMLInputElement>("[data-tab-rename]")!;
    expect(field).not.toBeNull();
    expect(document.activeElement).toBe(field);
    expect(field.placeholder).toBe("admin@127.0.0.1:22");
    field.value = "edge-1";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
    expect(calls.rename).toHaveBeenCalledTimes(1);
    expect(calls.rename).toHaveBeenCalledWith(1, "edge-1");
    // The field going away (blur) adds nothing.
    field.dispatchEvent(new FocusEvent("blur"));
    expect(calls.rename).toHaveBeenCalledTimes(1);
  });

  test("Escape leaves the name as it was", () => {
    const { calls } = show(
      pane([1]),
      { 1: info("127.0.0.1") },
      { renaming: () => 1 },
    );
    const field =
      document.querySelector<HTMLInputElement>("[data-tab-rename]")!;
    field.value = "oops";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    expect(calls.rename).toHaveBeenCalledWith(1, null);
  });

  test("an empty name is sent as empty: the default comes back", async () => {
    const { calls } = show(
      pane([1]),
      { 1: info("edge-1", { renamed: true }) },
      { renaming: () => 1 },
    );
    const field =
      document.querySelector<HTMLInputElement>("[data-tab-rename]")!;
    expect(field.value).toBe("edge-1");
    // The whole name is selected, so that typing (or Backspace) replaces it.
    await tick();
    expect([field.selectionStart, field.selectionEnd]).toEqual([0, 6]);
    field.value = "";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
    expect(calls.rename).toHaveBeenCalledWith(1, "");
  });

  test("a view's tab is not renamed", () => {
    const { calls } = show(pane([1]), {
      1: info("Preferences", { view: "preferences" }),
    });
    tabEl(1).dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(calls.startRename).not.toHaveBeenCalled();
  });
});

describe("marks", () => {
  test("a tab that printed something while not shown says so", () => {
    show(pane([1, 2]), {
      1: info("a"),
      2: info("b", { unseen: "output" }),
    });
    expect(tabEl(1).dataset.tabUnseen).toBeUndefined();
    expect(tabEl(2).dataset.tabUnseen).toBe("output");
    expect(tabEl(2).querySelector("[data-tab-mark=output]")).not.toBeNull();
    expect(tabEl(2).textContent).toContain("Has new output");
  });

  test("a bell is marked as one", () => {
    show(pane([1, 2]), {
      1: info("a"),
      2: info("b", { unseen: "bell" }),
    });
    expect(tabEl(2).querySelector("[data-tab-mark=bell]")).not.toBeNull();
    expect(tabEl(2).textContent).toContain("Rang the bell");
  });

  test("the mark goes when the tab is looked at", () => {
    const infos: Record<number, TabInfo> = reactiveProps({
      1: info("a"),
      2: info("b", { unseen: "output" }),
    });
    show(pane([1, 2]), infos);
    expect(tabEl(2).dataset.tabUnseen).toBe("output");
    infos[2] = info("b");
    flushSync();
    expect(tabEl(2).dataset.tabUnseen).toBeUndefined();
  });
});

describe("the list of a pane's tabs", () => {
  test("a pane with several tabs has a button that lists them where it is", () => {
    const { calls } = show(pane([1, 2]), { 1: info("a"), 2: info("b") });
    const button = document.querySelector<HTMLElement>("[data-tab-list]")!;
    expect(button).not.toBeNull();
    button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(calls.tabList).toHaveBeenCalledTimes(1);
    expect(calls.tabList.mock.calls[0][0]).toBe(1);
  });

  test("a pane with one tab has none, and neither does a window without the list", () => {
    show(pane([1]), { 1: info("a") });
    expect(document.querySelector("[data-tab-list]")).toBeNull();
    unmount(component!);
    document.body.innerHTML = "";
    show(pane([1, 2]), { 1: info("a"), 2: info("b") }, { tabList: undefined });
    expect(document.querySelector("[data-tab-list]")).toBeNull();
  });
});
