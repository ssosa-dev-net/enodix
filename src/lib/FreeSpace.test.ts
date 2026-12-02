// What the Files tab says of the free space of the folder shown (#167) and
// the question before an upload that will not fit.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import FreeSpace from "./FreeSpace.svelte";
import NotEnoughSpace from "./NotEnoughSpace.svelte";
import { sizeTexts } from "./files";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function show(
  Component: typeof FreeSpace | typeof NotEnoughSpace,
  props: Record<string, unknown>,
): HTMLElement {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(Component as typeof FreeSpace, {
    target,
    props: props as { space: null },
  });
  flushSync();
  return target;
}

test("a known free space shows the free and the total", () => {
  const target = show(FreeSpace, {
    space: { free: 3 * 1024 * 1024, total: 16 * 1024 * 1024 },
  });
  const mark = target.querySelector("[data-files-space]");
  expect(mark?.getAttribute("data-files-space")).toBe("known");
  expect(target.querySelector("[data-files-space-free]")?.textContent).toBe(
    "3.0 MiB",
  );
  expect(target.querySelector("[data-files-space-total]")?.textContent).toBe(
    "16 MiB",
  );
});

test("an unknown free space says the device does not say, with no number", () => {
  const target = show(FreeSpace, { space: null });
  const mark = target.querySelector("[data-files-space]");
  expect(mark?.getAttribute("data-files-space")).toBe("unknown");
  expect(mark?.textContent).toContain("does not say");
  expect(mark?.textContent).not.toMatch(/\d/);
});

test("the not enough space question gives both numbers and says nothing was written", () => {
  const target = show(NotEnoughSpace, {
    space: { free: 1024 * 1024, needed: 8 * 1024 * 1024 },
  });
  expect(target.querySelector("[data-space-free]")?.textContent).toBe(
    "1.0 MiB",
  );
  expect(target.querySelector("[data-space-needed]")?.textContent).toBe(
    "8.0 MiB",
  );
  expect(target.textContent).toContain("Nothing was written");
});

test("nothing is shown while the space is not asked yet", () => {
  const target = show(FreeSpace, {});
  expect(target.querySelector("[data-files-space]")).toBeNull();
});

test("a question whose two sizes round alike shows exact bytes", () => {
  const free = 1024 * 1024 * 10 + 100;
  const needed = 1024 * 1024 * 10 + 400;
  expect(sizeTexts(free, needed)).toEqual(["10,485,860 B", "10,486,160 B"]);
  const target = show(NotEnoughSpace, { space: { free, needed } });
  expect(target.querySelector("[data-space-free]")?.textContent).not.toBe(
    target.querySelector("[data-space-needed]")?.textContent,
  );
});

test("a question on a resumable row says the part was kept", () => {
  const target = show(NotEnoughSpace, {
    space: { free: 1024, needed: 4096 },
    kept: true,
  });
  expect(target.textContent).toContain("part already there was kept");
  expect(target.textContent).not.toContain("Nothing was written");
});
