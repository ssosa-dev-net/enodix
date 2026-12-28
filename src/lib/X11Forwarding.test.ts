// X11 forwarding in the window (#687): the question before a session connects,
// what it says of each kind, and the header's marker with its Stop.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import X11ForwardingCheck from "./X11ForwardingCheck.svelte";
import X11Marker from "./X11Marker.svelte";
import type { X11Decision, X11Kind } from "./session";
import { fakeShell, pastCardHold, settle } from "../test/shell";

let shown: ReturnType<typeof mount> | null = null;

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
});

const find = (selector: string) =>
  document.querySelector<HTMLElement>(selector);

async function ask(kind: X11Kind) {
  const ondecide = vi.fn<(decision: X11Decision) => void>();
  const question = {
    id: 4,
    name: "r1",
    host: "192.0.2.1",
    port: 22,
    through: [],
    kind,
  };
  shown = mount(X11ForwardingCheck, {
    target: document.body,
    props: { question, ready: true, ondecide },
  });
  await pastCardHold();
  const decisions = [
    ...document.querySelectorAll<HTMLElement>("[data-decision]"),
  ].map((button) => button.dataset.decision);
  return { ondecide, decisions };
}

test("limited says what the device can still do, and can be always allowed", async () => {
  const { ondecide, decisions } = await ask("limited");
  const said = find("[data-x11-allows]")!.textContent!;
  expect(said).toContain("read what you copy");
  expect(said).toContain("take over your keyboard");
  expect(find("[data-x11-question-where]")!.textContent).toBe(
    "192.0.2.1 port 22",
  );
  expect(decisions).toEqual([
    "withoutForwarding",
    "forwardThisSession",
    "alwaysForward",
  ]);
  // Enter lands on the safe answer.
  expect(document.activeElement).toBe(
    find("[data-decision=withoutForwarding]"),
  );
  find("[data-decision=alwaysForward]")!.click();
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("alwaysForward");
});

test("full says that nothing is held back, and is never for always", async () => {
  const { ondecide, decisions } = await ask("full");
  const said = find("[data-x11-allows]")!.textContent!;
  expect(said).toContain("no limits");
  expect(said.replace(/\s+/g, " ")).toContain("running programs as you");
  expect(decisions).toEqual(["withoutForwarding", "forwardThisSession"]);
  find("[data-x11-question]")!.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("withoutForwarding");
});

test("the marker is there while the session forwards, and stops it", async () => {
  const shell = fakeShell();
  let kind: X11Kind | null = "full";
  shell.answer("session_x11", () => kind);
  let refused = true;
  shell.answer("session_x11_stop", () => {
    if (refused) throw new Error("no such session");
    kind = null;
  });
  const onstopped = vi.fn();
  shown = mount(X11Marker, {
    target: document.body,
    props: { sessionId: 7, onstopped },
  });
  await settle();
  flushSync();
  expect(find("[data-x11-forwarded]")!.dataset.x11Forwarded).toBe("full");

  // A stop that failed is said, not only in a tooltip.
  find("[data-x11-stop]")!.click();
  await settle();
  flushSync();
  expect(find("[role=alert]")!.textContent).toContain("no such session");
  expect(onstopped).not.toHaveBeenCalled();

  refused = false;
  find("[data-x11-stop]")!.click();
  await settle();
  expect(onstopped).toHaveBeenCalledOnce();
  expect(shell.called("session_x11_stop")[0].args).toEqual({ id: 7 });
  await shell.emit("x11-changed", null);
  await settle();
  flushSync();
  expect(find("[data-x11-forwarded]")).toBeNull();
});
