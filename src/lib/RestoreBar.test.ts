// What a restored layout shows (#104): an offer that connects nothing, closed
// tabs with one button each, and a "Connect all" that never counts a
// production host.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import ClosedTab from "./ClosedTab.svelte";
import RestoreBar from "./RestoreBar.svelte";

let component: ReturnType<typeof mount> | undefined;
afterEach(() => {
  if (component) unmount(component);
  component = undefined;
  document.body.innerHTML = "";
});

function bar(props: Record<string, unknown>) {
  const handlers = {
    onrestore: vi.fn(),
    ondismiss: vi.fn(),
    onconnectall: vi.fn(),
  };
  component = mount(RestoreBar, {
    target: document.body,
    props: { offer: null, closed: 0, reconnectable: 0, ...handlers, ...props },
  });
  flushSync();
  return handlers;
}

/** The page text with its white space collapsed. */
const text = () =>
  (document.body.textContent ?? "").replace(/\s+/g, " ").trim();

const click = (selector: string) =>
  document
    .querySelector<HTMLElement>(selector)!
    .dispatchEvent(new MouseEvent("click", { bubbles: true }));

describe("the offer", () => {
  test("says what was open, and asks before restoring", () => {
    const handlers = bar({
      offer: {
        tabs: 6,
        panes: 2,
        windows: 0,
        names: ["r1", "r2", "r3", "r4", "r5", "r6"],
      },
    });
    expect(text()).toContain("6 tabs in 2 panes");
    expect(text()).toContain("r1, r2, r3, r4 and 2 more");
    expect(text()).not.toContain("session window");
    expect(text()).toContain("Nothing connects");
    expect(handlers.onrestore).not.toHaveBeenCalled();

    click("[data-layout-restore]");
    expect(handlers.onrestore).toHaveBeenCalledTimes(1);
    click("[data-layout-dismiss]");
    expect(handlers.ondismiss).toHaveBeenCalledTimes(1);
  });
});

test("the offer says how many session windows come with it", () => {
  bar({ offer: { tabs: 3, panes: 3, windows: 1, names: ["r1", "r2"] } });
  expect(text()).toContain(
    "3 tabs in 3 panes (r1, r2), with 1 session window.",
  );
  unmount(component!);
  bar({ offer: { tabs: 1, panes: 1, windows: 2, names: [] } });
  expect(text()).toContain("1 tab in 1 pane, with 2 session windows.");
});

describe("closed tabs", () => {
  test("one button connects all but the production hosts, which are named", () => {
    const handlers = bar({ closed: 3, reconnectable: 2 });
    expect(text()).toContain("3 tabs are closed");
    expect(text()).toContain("1 production host connects one by one");
    click("[data-connect-all]");
    expect(handlers.onconnectall).toHaveBeenCalledTimes(1);
    expect(document.querySelector("[data-connect-all]")!.textContent).toContain(
      "(2)",
    );
  });

  test("only production hosts are left: no connect-all button", () => {
    bar({ closed: 2, reconnectable: 0 });
    expect(document.querySelector("[data-connect-all]")).toBeNull();
    expect(text()).toContain("2 production hosts connect");
  });

  test("nothing shows when there is nothing to say", () => {
    bar({});
    expect(text()).toBe("");
  });
});

describe("a closed tab", () => {
  function closed(environment: "production" | null) {
    const onconnect = vi.fn();
    component = mount(ClosedTab, {
      target: document.body,
      props: {
        name: "core-1",
        address: "10.0.0.1",
        environment,
        production: false,
        focused: false,
        onconnect,
      },
    });
    flushSync();
    return onconnect;
  }

  test("connects only when its button is pressed", () => {
    const onconnect = closed(null);
    expect(onconnect).not.toHaveBeenCalled();
    expect(text()).toContain("core-1");
    click("[data-closed-connect]");
    expect(onconnect).toHaveBeenCalledTimes(1);
  });

  test("the keys land on a plain tab's button, never on a production one's", () => {
    const open = (environment: "production" | null) => {
      component = mount(ClosedTab, {
        target: document.body,
        props: {
          name: "core-1",
          address: null,
          environment,
          production: false,
          focused: true,
          onconnect: vi.fn(),
        },
      });
      flushSync();
      const button = document.querySelector("[data-closed-connect]");
      const focusedNow = document.activeElement === button;
      unmount(component);
      component = undefined;
      document.body.innerHTML = "";
      return focusedNow;
    };
    expect(open(null)).toBe(true);
    // One Enter or Space must not connect a production host.
    expect(open("production")).toBe(false);
  });

  test("a production host's button names it", () => {
    closed("production");
    expect(
      document.querySelector("[data-closed-connect]")!.textContent,
    ).toContain("Connect core-1 (production)");
    expect(text()).toContain("Production");
  });
});
