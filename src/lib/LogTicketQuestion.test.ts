// The ticket for the log file's name (#151): when the core says a session's
// log file has a `{ticket}`, the pane asks for it before the session opens,
// and the answer goes to the shell with the open. Skipping, or no ticket in
// the name, opens the session with none; a pane closed meanwhile opens
// nothing.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import TerminalSession from "./TerminalSession.svelte";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  document.body.innerHTML = "";
  shell = fakeShell();
  shell.answer("session_open", () => pending<unknown>().promise);
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

async function openTab() {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(TerminalSession, {
    target,
    props: {
      source: {
        kind: "target",
        target: {
          kind: "host",
          workspace: rootAt("/ws"),
          id: "edge-1",
          credentials: null,
        },
        name: "edge-1",
        title: "admin@edge-1",
      },
      tab: 1,
      workspace: rootAt("/ws"),
      groupSize: null,
      ongrouppaste: () => {},
      title: "admin@edge-1",
      address: null,
      jumpHost: null,
      role: null,
      safety: {
        environment: null,
        lineDelayMs: 0,
        waitPromptSecs: 0,
        encoding: "utf-8",
      },
      name: "edge-1",
      shown: true,
      focused: true,
      ondismiss: () => {},
    },
  });
  flushSync();
  await settle();
}

const question = () => document.querySelector("[data-log-ticket]");
const field = () =>
  document.querySelector<HTMLInputElement>("[data-log-ticket-input]")!;
const opens = () => shell.called("session_open");

async function type(text: string) {
  field().value = text;
  field().dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

test("a log file named with a ticket asks for it before the session opens, and sends it", async () => {
  shell.answer("log_ticket_needed", () => true);
  await openTab();
  expect(question()).not.toBeNull();
  expect(opens()).toHaveLength(0);
  expect(document.activeElement).toBe(field());

  await type("  CHG12345 ");
  document.querySelector<HTMLButtonElement>("[data-log-ticket-open]")!.click();
  await settle();
  expect(question()).toBeNull();
  expect(opens()).toHaveLength(1);
  expect(opens()[0].args.ticket).toBe("CHG12345");
});

test("Enter in the field answers it, and an empty answer is no ticket", async () => {
  shell.answer("log_ticket_needed", () => true);
  await openTab();
  document
    .querySelector<HTMLFormElement>("[data-log-ticket] form")!
    .dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  await settle();
  expect(opens()).toHaveLength(1);
  expect(opens()[0].args.ticket).toBeNull();
});

test("No ticket and Escape open the session without one", async () => {
  shell.answer("log_ticket_needed", () => true);
  await openTab();
  document.querySelector<HTMLButtonElement>("[data-log-ticket-skip]")!.click();
  await settle();
  expect(opens()[0].args.ticket).toBeNull();

  unmount(component!);
  component = null;
  document.body.innerHTML = "";
  shell.calls.length = 0;
  await openTab();
  document
    .querySelector("[data-log-ticket]")!
    .dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  await settle();
  expect(opens()).toHaveLength(1);
  expect(opens()[0].args.ticket).toBeNull();
});

test("a file name with no ticket opens the session at once", async () => {
  shell.answer("log_ticket_needed", () => false);
  await openTab();
  expect(question()).toBeNull();
  expect(opens()).toHaveLength(1);
  expect(opens()[0].args.ticket).toBeNull();
});

test("a pane closed while it asks opens no session", async () => {
  shell.answer("log_ticket_needed", () => true);
  await openTab();
  expect(question()).not.toBeNull();
  unmount(component!);
  component = null;
  await settle();
  expect(opens()).toHaveLength(0);
});
