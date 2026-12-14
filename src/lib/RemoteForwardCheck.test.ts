// The question before a remote port forward (#126) is opened: exactly where
// the device listens and what it reaches, a warning when that is not this
// computer or the device listens beyond its loopback, and the safe answer
// first.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { CARD_HOLD_MS } from "./cardHold.svelte";
import { pastCardHold } from "../test/shell";
import RemoteForwardCheck from "./RemoteForwardCheck.svelte";
import type { RemoteForwardQuestion } from "./session";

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

const question: RemoteForwardQuestion = {
  id: 41,
  name: "r1",
  host: "10.0.0.7",
  port: 22,
  forward: "web",
  spec: "R 8080:127.0.0.1:3000",
  listenAddress: "127.0.0.1",
  listenPort: 8080,
  listenLoopback: true,
  toHost: "127.0.0.1",
  toAddresses: ["127.0.0.1"],
  toPort: 3000,
  toLoopback: true,
};

async function show(asked: RemoteForwardQuestion) {
  const ondecide = vi.fn();
  shown = mount(RemoteForwardCheck, {
    target,
    props: { question: asked, ready: true, ondecide },
  });
  flushSync();
  await pastCardHold();
  flushSync();
  await tick();
  return ondecide;
}

const decision = (name: string) =>
  target.querySelector<HTMLButtonElement>(`[data-decision=${name}]`);

test("a forward to this computer names both ends, and Connect without it has the keys", async () => {
  const ondecide = await show(question);
  expect(target.querySelector("[data-remote-question]")).not.toBeNull();
  expect(
    target.querySelector("[data-remote-question-listen]")?.textContent,
  ).toBe("127.0.0.1:8080");
  expect(
    target.querySelector("[data-remote-question-target]")?.textContent,
  ).toBe("127.0.0.1:3000");
  expect(target.textContent).toContain("on this computer");
  expect(
    target.querySelector("[data-remote-question-device]")?.textContent,
  ).toBe("10.0.0.7:22");
  expect(target.querySelector("[data-remote-question-spec]")?.textContent).toBe(
    "R 8080:127.0.0.1:3000",
  );
  expect(target.querySelector("[data-remote-question-name]")).toBeNull();
  expect(target.querySelector("[data-remote-question-elsewhere]")).toBeNull();
  expect(target.querySelector("[data-remote-question-open]")).toBeNull();
  expect(document.activeElement).toBe(decision("doNotOpen"));

  target
    .querySelector("[data-remote-question]")
    ?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  expect(ondecide).toHaveBeenCalledWith("doNotOpen");
});

test("another machine, and a device listening everywhere, are warned of", async () => {
  const ondecide = await show({
    ...question,
    spec: "R *:9445:files.example:445",
    listenAddress: "*",
    listenPort: 9445,
    listenLoopback: false,
    toHost: "files.example",
    toAddresses: ["192.0.2.10", "2001:db8::10"],
    toPort: 445,
    toLoopback: false,
  });
  expect(
    target.querySelector("[data-remote-question-target]")?.textContent,
  ).toBe("192.0.2.10:445, [2001:db8::10]:445");
  expect(target.querySelector("[data-remote-question-name]")?.textContent).toBe(
    "files.example",
  );
  expect(
    target.querySelector("[data-remote-question-elsewhere]")?.textContent,
  ).toContain("not this computer");
  expect(
    target.querySelector("[data-remote-question-open]")?.textContent,
  ).toContain("every address");

  decision("alwaysOpen")?.click();
  expect(ondecide).toHaveBeenCalledWith("alwaysOpen");
});

test("a port the device picks is said in words", async () => {
  await show({ ...question, listenPort: 0, spec: "R 0:127.0.0.1:3000" });
  const listen = target.querySelector(
    "[data-remote-question-listen]",
  )?.textContent;
  expect(listen).toBe("127.0.0.1, a port the device picks");
});

test("a new card takes no answer for a moment, so a double-click on the card before lands nowhere (#350)", async () => {
  const ondecide = vi.fn();
  const shownAt = performance.now();
  shown = mount(RemoteForwardCheck, {
    target,
    props: { question, ready: true, ondecide },
  });
  flushSync();
  await tick();
  // The second click of a double-click, and a key held down, right after
  // the card appears.
  expect(target.querySelector("[data-card-held]")).not.toBeNull();
  expect(decision("alwaysOpen")?.disabled).toBe(true);
  decision("alwaysOpen")?.click();
  decision("openThisSession")?.click();
  target
    .querySelector("[data-remote-question]")
    ?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  expect(ondecide).not.toHaveBeenCalled();
  expect(document.activeElement).not.toBe(decision("doNotOpen"));

  await pastCardHold();
  flushSync();
  await tick();
  expect(performance.now() - shownAt).toBeGreaterThanOrEqual(CARD_HOLD_MS - 5);
  expect(target.querySelector("[data-card-held]")).toBeNull();
  expect(document.activeElement).toBe(decision("doNotOpen"));
  decision("alwaysOpen")?.click();
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("alwaysOpen");
});

test("the button that keeps an approval says it is this forward on this host (#350)", async () => {
  await show(question);
  expect(decision("alwaysOpen")?.textContent?.trim()).toBe(
    "Always open this forward on r1",
  );
});
