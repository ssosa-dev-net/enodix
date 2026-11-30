// The bottom notices (#98) in one column: the job bar, the vault card and
// the restore bar up at once are laid out one above the other in it, and
// none of them places itself, so none can be drawn over another's buttons.
// jsdom does no layout: what is on screen at 600, 1000 and 1400 px is the
// smoke test's (`bottomNotices` in scripts/smoke.mjs).

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import Harness from "../test/BottomNoticesHarness.svelte";
import { fakeShell, settle } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

test("the job bar, the vault card and the restore bar are in the one column, placed by it alone", async () => {
  fakeShell().answer("vault_status", () => "missing");
  shown = mount(Harness, { target });
  await settle();

  const column = target.querySelector<HTMLElement>("[data-bottom-notices]");
  expect(column).not.toBeNull();
  const notices = [...column!.children] as HTMLElement[];
  expect(notices.map((each) => Object.keys(each.dataset)[0])).toEqual([
    "jobStillRunning",
    "vaultNotice",
    "layoutOffer",
  ]);

  expect(getComputedStyle(column!).position).toBe("fixed");
  expect(getComputedStyle(column!).display).toBe("flex");
  expect(getComputedStyle(column!).flexDirection).toBe("column");
  for (const notice of notices) {
    const style = getComputedStyle(notice);
    expect(style.position, notice.outerHTML.slice(0, 60)).toBe("static");
    expect(style.transform, notice.outerHTML.slice(0, 60)).toMatch(/^(none|)$/);
  }

  // Each notice's buttons are its own: none is pulled out of its card.
  for (const button of column!.querySelectorAll("button")) {
    expect(getComputedStyle(button).position).toMatch(/^(static|relative|)$/);
  }
  expect(
    column!.querySelectorAll(
      "button[data-job-notice], button[data-vault-notice], button[data-layout-restore]",
    ).length,
  ).toBeGreaterThanOrEqual(4);
});
