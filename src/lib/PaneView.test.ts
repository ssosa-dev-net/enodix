// The split's dividers (#103): the parts take the shares the core keeps, and
// a divider asks the core to move (keys, double click); the core does it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import PaneView, { type PaneHandlers } from "./PaneView.svelte";
import type { LayoutNode } from "./layout";
import { preferences } from "./preferences.svelte";
import { reactiveProps } from "../test/reactive.svelte";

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

function split(first: number): LayoutNode {
  return {
    kind: "split",
    direction: "right",
    children: [pane(1), pane(2)],
    shares: [first, 1 - first],
  };
}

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

describe("the production frame", () => {
  const tabs = {
    1: { environment: "production" },
    2: { environment: "lab" },
    3: { environment: "production", member: true },
    4: { environment: "production", state: "disconnected" },
  } as Record<number, object>;
  const holding = (id: number, tab: number): LayoutNode => ({
    kind: "pane",
    id,
    tabs: [tab],
    active: tab,
  });
  const framed = (nodes: LayoutNode[], activePane: number) => {
    const handlers = {
      body: () => () => {},
      tab: (tab: number) => ({
        view: null,
        name: `r${tab}`,
        title: `r${tab}`,
        role: null,
        environment: null,
        state: "connected",
        member: false,
        ...tabs[tab],
      }),
    } as unknown as PaneHandlers;
    HTMLElement.prototype.scrollIntoView ??= () => {};
    component = mount(PaneView, {
      target: document.body,
      props: {
        node:
          nodes.length === 1
            ? nodes[0]
            : {
                kind: "split",
                direction: "right",
                children: nodes,
                shares: nodes.map(() => 1 / nodes.length),
              },
        activePane,
        several: nodes.length > 1,
        handlers,
        connects: false,
      },
    });
    flushSync();
    return [
      ...document.querySelectorAll<HTMLElement>("[data-production-frame].on"),
    ].map((frame) => Number(frame.dataset.productionFrame));
  };

  test("is on the production pane that has the keys, among several", () => {
    expect(framed([holding(1, 1), holding(2, 2)], 1)).toEqual([1]);
  });

  test("is off while another pane has the keys, but for a group's member", () => {
    expect(framed([holding(1, 1), holding(2, 2), holding(3, 3)], 2)).toEqual([
      3,
    ]);
  });

  test("one pane alone has it only when chosen so", () => {
    expect(framed([holding(1, 1)], 1)).toEqual([]);
    unmount(component!);
    preferences.current.alwaysFrameProduction = true;
    expect(framed([holding(1, 1)], 1)).toEqual([1]);
    preferences.current.alwaysFrameProduction = false;
  });

  test("a closed session's line and frame are grey", () => {
    framed([holding(1, 4), holding(2, 2)], 1);
    expect(
      document.querySelector("[data-production-frame].ended"),
    ).toBeTruthy();
    expect(document.querySelector("[data-tab-production].ended")).toBeTruthy();
  });
});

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

  test("keys pressed while the core's answers arrive keep adding up", () => {
    const divider = vi.fn();
    const handlers = {
      divider,
      body: () => () => {},
      tab: () => null,
    } as unknown as PaneHandlers;
    const props = reactiveProps({
      node: split(0.5),
      activePane: 1,
      several: true,
      handlers,
      connects: false,
    });
    component = mount(PaneView, { target: document.body, props });
    flushSync();
    const handle = document.querySelector<HTMLElement>("[data-divider]")!;
    const press = () =>
      handle.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }),
      );

    press();
    press();
    expect(divider).toHaveBeenLastCalledWith(1, "right", expect.closeTo(0.46));
    // The answer to the first key comes after the second was sent...
    props.node = split(0.48);
    flushSync();
    // ...and the third counts from the second, not from the answer.
    press();
    expect(divider).toHaveBeenLastCalledWith(1, "right", expect.closeTo(0.44));
    // The answer to the last one clears it: the next counts from there.
    props.node = split(0.44);
    flushSync();
    press();
    expect(divider).toHaveBeenLastCalledWith(1, "right", expect.closeTo(0.42));
  });

  test("a double click forgets the keys not answered", () => {
    const divider = show(split(0.5));
    const handle = document.querySelector<HTMLElement>("[data-divider]")!;
    const press = () =>
      handle.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }),
      );
    press();
    handle.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(divider).toHaveBeenLastCalledWith(1, "right", null);
    // The core refused both; the divider is where it was shown.
    press();
    expect(divider).toHaveBeenLastCalledWith(1, "right", expect.closeTo(0.48));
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

  test("a drag shows the panes following the pointer and keeps one ratio", () => {
    const divider = show({
      kind: "split",
      direction: "right",
      children: [pane(1), pane(2)],
      shares: [0.5, 0.5],
    });
    const handle = document.querySelector<HTMLElement>("[data-divider]")!;
    const rect = (left: number, right: number) =>
      ({ left, right, top: 0, bottom: 300, width: right - left }) as DOMRect;
    // jsdom lays nothing out: 800 wide, the divider 4 in the middle.
    handle.previousElementSibling!.getBoundingClientRect = () => rect(0, 398);
    handle.getBoundingClientRect = () => rect(398, 402);
    handle.nextElementSibling!.getBoundingClientRect = () => rect(402, 800);
    handle.setPointerCapture = () => {};
    const grows = () =>
      [...document.querySelectorAll<HTMLElement>(".pane")].map((element) =>
        Number(element.style.flexGrow),
      );
    const event = (type: string, clientX: number) =>
      handle.dispatchEvent(
        new MouseEvent(type, { clientX, button: 0, bubbles: true }),
      );

    event("pointerdown", 400);
    event("pointermove", 600);
    flushSync();
    // At 600: (600 - 2) of the 796 pixels the two panes share.
    expect(grows()[0]).toBeCloseTo(598 / 796);
    expect(grows()[1]).toBeCloseTo(198 / 796);
    expect(divider).not.toHaveBeenCalled();

    event("pointerup", 600);
    flushSync();
    expect(divider).toHaveBeenCalledTimes(1);
    expect(divider).toHaveBeenCalledWith(1, "right", expect.closeTo(598 / 796));
    // Released: the panes stay where they were put until the core answers.
    expect(grows()[0]).toBeCloseTo(598 / 796);
  });

  test("a divider drag whose capture is lost ends, keeping the ratio shown", () => {
    const divider = show(split(0.5));
    const handle = document.querySelector<HTMLElement>("[data-divider]")!;
    const rect = (left: number, right: number) =>
      ({ left, right, top: 0, bottom: 300, width: right - left }) as DOMRect;
    handle.previousElementSibling!.getBoundingClientRect = () => rect(0, 398);
    handle.getBoundingClientRect = () => rect(398, 402);
    handle.nextElementSibling!.getBoundingClientRect = () => rect(402, 800);
    handle.setPointerCapture = () => {};
    const event = (type: string, clientX: number) =>
      handle.dispatchEvent(
        new MouseEvent(type, { clientX, button: 0, bubbles: true }),
      );
    event("pointerdown", 400);
    event("pointermove", 600);
    handle.dispatchEvent(new Event("lostpointercapture"));
    flushSync();
    expect(divider).toHaveBeenCalledTimes(1);
    // The drag is over: a later move changes nothing.
    event("pointermove", 100);
    event("pointerup", 100);
    flushSync();
    expect(divider).toHaveBeenCalledTimes(1);
  });
});

describe("a tab drag", () => {
  const tabInfo = (name: string) => ({
    view: null,
    name,
    title: name,
    role: null,
    environment: null,
    state: "connected" as const,
    member: false,
  });

  function showTabs() {
    const move = vi.fn();
    const handlers = {
      body: () => () => {},
      tab: (tab: number) => tabInfo(`tab ${tab}`),
      activate: vi.fn(),
      move,
    } as unknown as PaneHandlers;
    component = mount(PaneView, {
      target: document.body,
      props: {
        node: { kind: "pane", id: 1, tabs: [1, 2], active: 1 } as LayoutNode,
        activePane: 1,
        several: false,
        handlers,
        connects: false,
      },
    });
    flushSync();
    const tab = document.querySelector<HTMLElement>(
      '[role=tab][data-tab="1"]',
    )!;
    tab.setPointerCapture = () => {};
    return { move, tab };
  }

  const at = (tab: HTMLElement, type: string, clientX: number) =>
    tab.dispatchEvent(
      new MouseEvent(type, { clientX, clientY: 5, button: 0, bubbles: true }),
    );

  test("is over when the pointer capture is lost without pointerup", () => {
    Element.prototype.scrollIntoView = () => {};
    const { move, tab } = showTabs();
    const pane = document.querySelector<HTMLElement>("[data-pane]")!;
    document.elementFromPoint = () => pane;

    at(tab, "pointerdown", 10);
    at(tab, "pointermove", 100);
    flushSync();
    expect(tab.classList.contains("dragging")).toBe(true);

    tab.dispatchEvent(new Event("lostpointercapture"));
    flushSync();
    expect(tab.classList.contains("dragging")).toBe(false);
    expect(move).not.toHaveBeenCalled();

    // Neither the next move nor a release elsewhere drops the tab.
    at(tab, "pointermove", 200);
    at(tab, "pointerup", 200);
    flushSync();
    expect(tab.classList.contains("dragging")).toBe(false);
    expect(move).not.toHaveBeenCalled();
  });

  test("still drops the tab on pointerup", () => {
    Element.prototype.scrollIntoView = () => {};
    const { move, tab } = showTabs();
    const pane = document.querySelector<HTMLElement>("[data-pane]")!;
    document.elementFromPoint = () => pane;
    at(tab, "pointerdown", 10);
    at(tab, "pointermove", 100);
    at(tab, "pointerup", 100);
    expect(move).toHaveBeenCalledTimes(1);
  });
});
