// A view loaded when first shown (#81): "Loading…", then the component with
// its props, a callback reaching the caller, and a failed load with a retry.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import Probe from "../test/LazyProbe.svelte";
import { settle } from "../test/shell";
import Lazy from "./Lazy.svelte";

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
  vi.restoreAllMocks();
});

test("it says Loading, then shows the component with its props and callbacks", async () => {
  let release!: () => void;
  const load = () =>
    new Promise<{ default: typeof Probe }>((resolve) => {
      release = () => resolve({ default: Probe });
    });
  const picked: string[] = [];
  shown = mount(Lazy<{ label: string; onpick: (v: string) => void }>, {
    target,
    props: { load, props: { label: "Hello", onpick: (v) => picked.push(v) } },
  });
  await settle();
  expect(target.querySelector("[data-view-loading]")?.textContent).toContain(
    "Loading",
  );
  release();
  await settle();
  expect(target.querySelector("[data-view-loading]")).toBeNull();
  const button = target.querySelector<HTMLButtonElement>("[data-probe]")!;
  expect(button.textContent).toBe("Hello");
  button.click();
  expect(picked).toEqual(["Hello"]);
});

test("a failed load says so, logs, and Retry loads again", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  let calls = 0;
  const load = async () => {
    if (++calls === 1) throw new Error("chunk gone");
    return { default: Probe };
  };
  shown = mount(Lazy<{ label: string; onpick: (v: string) => void }>, {
    target,
    props: { load, props: { label: "Again", onpick: () => {} } },
  });
  await settle();
  expect(target.querySelector("[data-view-failed]")).not.toBeNull();
  expect(target.querySelector("[data-view-loading]")).toBeNull();
  expect(log).toHaveBeenCalled();
  target.querySelector<HTMLButtonElement>("[data-view-retry]")!.click();
  await settle();
  expect(target.querySelector("[data-view-failed]")).toBeNull();
  expect(target.querySelector("[data-probe]")?.textContent).toBe("Again");
  expect(calls).toBe(2);
});
