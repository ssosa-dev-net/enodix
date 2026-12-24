// The session header's marker of its port forwards (#21): what it says while
// a remote one waits for the device (#528), and what its list says then.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ForwardsMarker from "./ForwardsMarker.svelte";
import { forwards, type ForwardStatus } from "./forwards.svelte";
import { fakeShell, settle } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

const back = { name: "back", spec: "R 8080:127.0.0.1:80", lastFailure: null };
const waiting: ForwardStatus = { ...back, state: "waiting" };
const failed: ForwardStatus = {
  ...back,
  state: "failed",
  reason: "no answer within 15 s",
};
const proxy: ForwardStatus = {
  name: "proxy",
  spec: "D 1080",
  lastFailure: null,
  state: "listening",
  address: "127.0.0.1",
  port: 1080,
};

const marker = () =>
  target.querySelector<HTMLButtonElement>("[data-forwards-marker]");

/** The session's forwards are these now. */
function now(...list: ForwardStatus[]) {
  forwards.sessions = [{ id: 1, name: "r1", title: null, forwards: list }];
  flushSync();
}

beforeEach(async () => {
  fakeShell().answer("forwards_list", () => []);
  target = document.createElement("div");
  document.body.append(target);
  shown = mount(ForwardsMarker, { target, props: { sessionId: 1 } });
  await settle();
  flushSync();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  forwards.sessions = [];
});

test("it says that the forwards wait, are open or are not", () => {
  expect(marker()).toBeNull();
  now(waiting);
  expect(marker()!.textContent!.trim()).toBe("Forwards waiting");
  expect(marker()!.classList.contains("failing")).toBe(false);
  now(waiting, proxy);
  expect(marker()!.textContent!.trim()).toBe("Forwarding 1");
  now(failed, { ...waiting, name: "more" });
  expect(marker()!.textContent!.trim()).toBe("Forwards not open");
  expect(marker()!.classList.contains("failing")).toBe(true);
});

test("its list says which one waits, and stops only what is open", () => {
  now(waiting, proxy);
  marker()!.click();
  flushSync();
  const row = (name: string) =>
    target.querySelector<HTMLElement>(`[data-forward-row=${name}]`)!;
  expect(row("back").textContent).toContain("Waiting for the device to answer");
  expect(row("back").dataset.forwardState).toBe("waiting");
  expect(row("back").querySelector("button")).toBeNull();
  expect(row("proxy").querySelector("button")).not.toBeNull();
});
