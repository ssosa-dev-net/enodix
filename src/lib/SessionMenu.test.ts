// The session menu opens inside the window and is not shown before it is
// placed there (#105).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import SessionMenu from "./SessionMenu.svelte";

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
