// The split's dividers (#103): the parts take the shares the core keeps, and
// a divider asks the core to move (keys, double click); the core does it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import PaneView, { type PaneHandlers } from "./PaneView.svelte";
import type { LayoutNode } from "./layout";

// The window's buttons ask Tauri for the window; there is none here.
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => false,
    onResized: async () => () => {},
    onFocusChanged: async () => () => {},
  }),
}));

let component: ReturnType<typeof mount> | undefined;
afterEach(() => {
  if (component) unmount(component);
  component = undefined;
  document.body.innerHTML = "";
});

const pane = (id: number): LayoutNode => ({
  kind: "pane",
  id,
  tabs: [],
  active: null,
});

function show(node: LayoutNode) {
  const divider = vi.fn();
  const handlers = {
    divider,
    body: () => () => {},
    tab: () => null,
  } as unknown as PaneHandlers;
  component = mount(PaneView, {
    target: document.body,
    props: { node, activePane: 1, several: true, handlers, connects: false },
  });
  flushSync();
  return divider;
}

describe("split dividers", () => {
  test("the panes take the shares of the layout", () => {
    show({
      kind: "split",
      direction: "right",
      children: [pane(1), pane(2), pane(3)],
      shares: [0.5, 0.3, 0.2],
    });
    const grows = [
      ...document.querySelectorAll<HTMLElement>("[data-pane].pane"),
    ].map((element) => element.style.flexGrow);
    expect(grows).toEqual(["0.5", "0.3", "0.2"]);
    expect(document.querySelectorAll("[data-divider]")).toHaveLength(2);
  });

  test("an arrow key asks the core to move the divider one step", () => {
    const divider = show({
      kind: "split",
      direction: "right",
      children: [pane(1), pane(2)],
      shares: [0.5, 0.5],
    });
    const handle = document.querySelector<HTMLElement>("[data-divider]")!;
    handle.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
    );
    expect(divider).toHaveBeenCalledWith(1, "right", 0.52);
    handle.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }),
    );
    expect(divider).toHaveBeenCalledTimes(1);
  });

  test("a double click evens the two panes", () => {
    const divider = show({
      kind: "split",
      direction: "down",
      children: [pane(1), pane(2)],
      shares: [0.8, 0.2],
    });
    document
      .querySelector<HTMLElement>("[data-divider]")!
      .dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(divider).toHaveBeenCalledWith(1, "down", null);
  });

  test("a divider is named by the last pane of the part before it", () => {
    const divider = show({
      kind: "split",
      direction: "right",
      children: [
        {
          kind: "split",
          direction: "down",
          children: [pane(1), pane(2)],
          shares: [0.5, 0.5],
        },
        pane(3),
      ],
      shares: [0.5, 0.5],
    });
    document
      .querySelector<HTMLElement>('[data-divider="right"]')!
      .dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(divider).toHaveBeenCalledWith(2, "right", null);
  });
});
