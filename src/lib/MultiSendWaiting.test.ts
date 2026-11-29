// The note a multi-send member's header shows while it waits for the next
// line of the group (#118): it appears when the shell says the session
// waits, and goes when the shell says the line is over.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import MultiSendWaiting from "./MultiSendWaiting.svelte";
import { waiting } from "./multiSend.svelte";
import { fakeShell } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  waiting.sessions = [];
});

const note = () => document.querySelector("[data-waiting-for-line]");

describe("waiting for the next line", () => {
  test("shows while the shell says this session waits, and only then", async () => {
    const shell = fakeShell();
    component = mount(MultiSendWaiting, {
      target: document.body,
      props: { sessionId: 7 },
    });
    flushSync();
    expect(note()).toBeNull();

    // The listener is in place once the first event gets through.
    await vi.waitFor(async () => {
      await shell.emit("multi-send-waiting", [7]);
      flushSync();
      expect(note()?.textContent).toContain("waiting for the next line");
    });

    // Another session waiting is not this one.
    await shell.emit("multi-send-waiting", [8]);
    flushSync();
    expect(note()).toBeNull();

    await shell.emit("multi-send-waiting", [7, 8]);
    flushSync();
    expect(note()).not.toBeNull();

    // The line is over.
    await shell.emit("multi-send-waiting", []);
    flushSync();
    expect(note()).toBeNull();
  });

  test("shows nothing for a session that is not open yet", async () => {
    const shell = fakeShell();
    component = mount(MultiSendWaiting, {
      target: document.body,
      props: { sessionId: null },
    });
    await shell.emit("multi-send-waiting", [7]);
    flushSync();
    expect(note()).toBeNull();
  });
});
