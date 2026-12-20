// Quitting and switching workspace ask about text edited in a Files tab and
// not saved (#167): the app's two questions name it, and Cancel has the
// focus.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import ConfirmQuit from "./ConfirmQuit.svelte";
import ConfirmSwitch from "./ConfirmSwitch.svelte";
import {
  setUnsavedEdit,
  unsavedEdits,
  unsavedEditsText,
} from "./fileTransfers.svelte";

let shown: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  document.body.replaceChildren();
  setUnsavedEdit("r1", false);
  setUnsavedEdit("r2", false);
});

test("the count follows the hosts whose tabs hold unsaved text", () => {
  expect(unsavedEdits()).toBe(0);
  setUnsavedEdit("r1", true);
  setUnsavedEdit("r2", true);
  expect(unsavedEdits()).toBe(2);
  setUnsavedEdit("r1", false);
  expect(unsavedEdits()).toBe(1);
  expect(unsavedEditsText(1)).toContain("1 file");
  expect(unsavedEditsText(2)).toContain("2 files");
});

test("the quit question names unsaved text alone, with Cancel focused", () => {
  shown = mount(ConfirmQuit, {
    target: document.body,
    props: {
      product: "enodix",
      live: 0,
      elsewhere: 0,
      edits: 1,
      onquit: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  const text = document.body.querySelector("[data-confirm-quit]")!.textContent;
  expect(text).toContain("1 file open in an editor has unsaved changes");
  expect(text).toContain("drops the unsaved text");
  expect(
    document.body
      .querySelector("[data-quit-edits]")!
      .getAttribute("data-quit-edits"),
  ).toBe("1");
  expect(document.activeElement?.getAttribute("data-quit")).toBe("cancel");
});

test("the switch question names unsaved text even with no session open", () => {
  shown = mount(ConfirmSwitch, {
    target: document.body,
    props: {
      from: "Lab",
      live: 0,
      edits: 2,
      onkeep: () => {},
      onclosesessions: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  const dialog = document.body.querySelector("[data-confirm-switch]")!;
  expect(dialog.getAttribute("data-switch-edits")).toBe("2");
  expect(dialog.querySelector("[data-switch-unsaved]")!.textContent).toContain(
    "2 files open in editors have unsaved changes",
  );
  expect(document.activeElement?.getAttribute("data-switch")).toBe("cancel");
});
