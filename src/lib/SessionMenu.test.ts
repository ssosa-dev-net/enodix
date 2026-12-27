// The session menu opens inside the window and is not shown before it is
// placed there (#105).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import SessionMenu, { grouped } from "./SessionMenu.svelte";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

test("in a small window the menu is hidden until it ends inside it", async () => {
  vi.stubGlobal("innerWidth", 300);
  vi.stubGlobal("innerHeight", 200);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 180,
    height: 150,
  } as DOMRect);
  const entries = ["a", "b"].map((id) => ({ id, label: id, run: () => {} }));
  component = mount(SessionMenu, {
    target: document.body,
    props: { entries, x: 280, y: 190, onclose: () => {} },
  });
  flushSync();
  const menu = document.querySelector<HTMLElement>("[data-session-actions]")!;
  expect(menu.style.visibility).toBe("hidden");
  await vi.waitFor(() => expect(menu.style.visibility).toBe("visible"));
  expect(menu.style.left).toBe("116px");
  expect(menu.style.top).toBe("46px");
});

test("a menu taller than the room below its button scrolls there, not over the button", async () => {
  // A session's menu in an 800 x 520 window: fourteen entries under the
  // header's button (#135 made it two longer).
  vi.stubGlobal("innerWidth", 800);
  vi.stubGlobal("innerHeight", 520);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 192,
    height: 480,
  } as DOMRect);
  const entries = ["a", "b"].map((id) => ({ id, label: id, run: () => {} }));
  component = mount(SessionMenu, {
    target: document.body,
    props: { entries, x: 600, y: 64, onclose: () => {} },
  });
  flushSync();
  const menu = document.querySelector<HTMLElement>("[data-session-actions]")!;
  await vi.waitFor(() => expect(menu.style.visibility).toBe("visible"));
  expect(menu.style.top).toBe("64px");
  expect(menu.style.maxHeight).toBe("452px");
});

test("a session's actions stand under Terminal, Send and Session", () => {
  const ids = (entries: ReturnType<typeof grouped>) =>
    entries.map((entry) =>
      "separator" in entry ? `- ${entry.label}` : entry.id,
    );
  const actions = [
    "files",
    "duplicate",
    "move-to-3",
    "select-all",
    "record",
    "disconnect",
    "multi-send",
    "close-tab",
  ].map((id) => ({ id, label: id, run: () => {} }));
  expect(ids(grouped(actions))).toEqual([
    "duplicate",
    "files",
    "- Terminal",
    "select-all",
    "- Send",
    "multi-send",
    "record",
    "- Session",
    "move-to-3",
    "disconnect",
    "close-tab",
  ]);
  // Another menu of the kind (the tabs of a pane) stays as it is.
  const tabs = actions.filter(({ id }) => id !== "select-all");
  expect(ids(grouped(tabs))).toEqual(tabs.map(({ id }) => id));
});
