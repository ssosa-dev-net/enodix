// The Snippets side view (`SnippetsView.svelte`): the reason a snippet could
// not be sent or run is shown here, in the view that is on screen (#73). It
// was drawn only by the Hosts view, so a refusal such as "the snippet
// changed since you checked it" was invisible to someone sending from this
// one.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import SnippetsView from "./SnippetsView.svelte";
import { inventory } from "./inventory.svelte";
import { fakeShell } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  fakeShell();
  inventory.editError = null;
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.editError = null;
  document.body.innerHTML = "";
});

function show() {
  component = mount(SnippetsView, {
    target: document.body,
    props: { target: "r1", onsend: () => {} },
  });
  flushSync();
}

describe("the reason a snippet was not sent", () => {
  test("is shown in the view, and Dismiss clears it", () => {
    show();
    expect(document.querySelector("[data-snippet-error]")).toBeNull();

    inventory.editError =
      "Cannot run Backup: the snippet changed since you checked it, so nothing was sent; look again.";
    flushSync();
    const shown = document.querySelector("[data-snippet-error]");
    expect(shown?.textContent).toContain("changed since you checked it");
    expect(shown?.getAttribute("role")).toBe("alert");

    shown?.querySelector("button")?.click();
    flushSync();
    expect(document.querySelector("[data-snippet-error]")).toBeNull();
    expect(inventory.editError).toBeNull();
  });
});
