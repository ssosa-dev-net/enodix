// Closing a session window (#88, #167): the question names its live
// sessions, and the Files tabs' transfers and unsaved text when they have
// any.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import ConfirmCloseWindow from "./ConfirmCloseWindow.svelte";

let shown: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
});

function show(props: { live: string[]; transfers?: number; edits?: number }) {
  const handlers = {
    ondock: vi.fn(),
    onclosesessions: vi.fn(),
    oncancel: vi.fn(),
  };
  shown = mount(ConfirmCloseWindow, {
    target: document.body,
    props: { production: false, ...props, ...handlers },
  });
  flushSync();
  return handlers;
}

const root = () =>
  document.body.querySelector<HTMLElement>("[data-confirm-close-window]")!;

test("live sessions and Files tabs are asked about together, Dock back first", () => {
  const handlers = show({ live: ["r1"], transfers: 1, edits: 2 });

  expect(root().textContent).toContain("1 session still open here: r1");
  expect(root().textContent).toContain(
    "1 transfer is running or waiting in Files tabs, and closing cancels it",
  );
  expect(root().textContent).toContain(
    "2 files open in editors have unsaved changes",
  );
  // Docking back still closes the Files tabs, so Cancel has the focus.
  expect(document.activeElement).toBe(
    root().querySelector("[data-close-window=cancel]"),
  );
  root().querySelector<HTMLButtonElement>("[data-close-window=dock]")!.click();
  expect(handlers.ondock).toHaveBeenCalledOnce();
});

test("with only sessions to ask about, Dock back has the focus", () => {
  show({ live: ["r1"] });

  expect(document.activeElement).toBe(
    root().querySelector("[data-close-window=dock]"),
  );
});

test("with no session, Close ends the window and Cancel has the focus", () => {
  const handlers = show({ live: [], transfers: 3 });

  expect(root().querySelector("[data-close-window=dock]")).toBeNull();
  expect(root().textContent).toContain("3 transfers are running or waiting");
  expect(document.activeElement).toBe(
    root().querySelector("[data-close-window=cancel]"),
  );
  root().querySelector<HTMLButtonElement>("[data-close-window=close]")!.click();
  expect(handlers.onclosesessions).toHaveBeenCalledOnce();
});

test("sessions alone are asked about as before", () => {
  show({ live: ["r1", "r2"] });

  expect(root().querySelector("[data-close-window-files]")).toBeNull();
  expect(root().textContent).toContain("2 sessions still open here");
});
