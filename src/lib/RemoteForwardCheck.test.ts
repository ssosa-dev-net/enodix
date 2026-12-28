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
  through: [],
  forward: "web",
  spec: "R 8080:127.0.0.1:3000",
  kind: "remote",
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

// A workspace's local and dynamic forwards ask too (#98): this computer
// would listen, and any program on it could use the port.
const local: RemoteForwardQuestion = {
  ...question,
  forward: "gui",
  spec: "L 8443:10.0.0.1:443",
  kind: "local",
  listenAddress: "127.0.0.1",
  listenPort: 8443,
  listenLoopback: true,
  toHost: "10.0.0.1",
  toAddresses: [],
  toPort: 443,
  toLoopback: false,
};

test("a local forward names where this computer listens and what the device reaches", async () => {
  const ondecide = await show(local);
  const card = target.querySelector("[data-remote-question=gui]");
  expect(card?.getAttribute("data-forward-question-kind")).toBe("local");
  expect(card?.getAttribute("aria-label")).toBe("Open a port forward?");
  expect(target.querySelector("h2")?.textContent).toBe(
    "Open a port to 10.0.0.1:443 through r1?",
  );
  expect(
    target.querySelector("[data-remote-question-listen]")?.textContent,
  ).toBe("127.0.0.1:8443");
  expect(
    target.querySelector("[data-remote-question-target]")?.textContent,
  ).toBe("10.0.0.1:443");
  expect(
    target.querySelector("[data-remote-question-device]")?.textContent,
  ).toBe("10.0.0.7:22");
  expect(target.querySelector("[data-remote-question-spec]")?.textContent).toBe(
    "L 8443:10.0.0.1:443",
  );
  expect(
    target.querySelector("[data-forward-question-anyone]")?.textContent,
  ).toContain("Any program on this computer");
  // The remote forward's own warnings are not about this one.
  expect(target.querySelector("[data-remote-question-elsewhere]")).toBeNull();
  expect(target.querySelector("[data-remote-question-open]")).toBeNull();
  // The safe answer has the keys, as for a remote forward.
  expect(document.activeElement).toBe(decision("doNotOpen"));
  expect(decision("alwaysOpen")?.textContent?.trim()).toBe(
    "Always open this forward on r1",
  );
  decision("openThisSession")?.click();
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("openThisSession");
});

test("a dynamic forward is called a SOCKS proxy with no login, on a free port", async () => {
  const ondecide = await show({
    ...local,
    forward: "proxy",
    spec: "D 0",
    kind: "dynamic",
    listenPort: 0,
    toHost: "",
    toPort: 0,
  });
  expect(target.querySelector("h2")?.textContent).toBe(
    "Open a SOCKS proxy through r1?",
  );
  expect(
    target.querySelector("[data-remote-question-listen]")?.textContent,
  ).toBe("127.0.0.1, a free port");
  expect(target.querySelector("[data-remote-question-target]")).toBeNull();
  expect(target.textContent).toContain("SOCKS5 proxy");
  expect(
    target.querySelector("[data-forward-question-anyone]")?.textContent,
  ).toContain("asks for no login");
  target
    .querySelector("[data-remote-question]")
    ?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  expect(ondecide).toHaveBeenCalledWith("doNotOpen");
});

test("a remote forward's card is still titled as one", async () => {
  await show(question);
  expect(target.querySelector("h2")?.textContent).toBe(
    "Let r1 reach this computer?",
  );
  expect(
    target
      .querySelector("[data-remote-question]")
      ?.getAttribute("data-forward-question-kind"),
  ).toBe("remote");
  expect(target.querySelector("[data-forward-question-anyone]")).toBeNull();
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

const press = (element: Element | null, type: string, detail: number) =>
  element?.dispatchEvent(
    new MouseEvent(type, { bubbles: true, cancelable: true, detail }),
  );

test("a click whose press began before the card was there, or as a double-click's second, approves nothing (#350)", async () => {
  const ondecide = vi.fn();
  shown = mount(RemoteForwardCheck, {
    target,
    props: { question, ready: true, ondecide },
  });
  flushSync();
  // Pressed as the card appears (the double-click's second press, made on
  // the card before or on this one in its first moment), released later.
  press(decision("alwaysOpen"), "mousedown", 1);
  await pastCardHold();
  press(decision("alwaysOpen"), "mouseup", 1);
  press(decision("alwaysOpen"), "click", 1);
  expect(ondecide).not.toHaveBeenCalled();

  // After the hold, the second click of a run: a double-click, whatever
  // the system's double-click time.
  press(decision("alwaysOpen"), "mousedown", 2);
  press(decision("alwaysOpen"), "click", 2);
  expect(ondecide).not.toHaveBeenCalled();

  // A press made on the card once it could be read acts.
  press(decision("openThisSession"), "mousedown", 1);
  press(decision("openThisSession"), "click", 1);
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("openThisSession");
});

const key = (
  element: Element | Document | null,
  type: string,
  init: KeyboardEventInit,
) => {
  const event = new KeyboardEvent(type, {
    bubbles: true,
    cancelable: true,
    ...init,
  });
  element?.dispatchEvent(event);
  return event;
};

test("a key held down from the card before, or repeating, answers nothing (#350)", async () => {
  const ondecide = vi.fn();
  shown = mount(RemoteForwardCheck, {
    target,
    props: { question, ready: true, ondecide },
  });
  flushSync();
  // Escape and Enter go down while the card is held (on the card before).
  key(document.body, "keydown", { key: "Escape", code: "Escape" });
  key(document.body, "keydown", { key: "Enter", code: "Enter" });
  await pastCardHold();
  flushSync();
  await tick();
  const card = target.querySelector("[data-remote-question]");
  expect(document.activeElement).toBe(decision("doNotOpen"));
  // Still down: its repeats, on the focused button, do nothing.
  for (const name of ["Escape", "Enter"]) {
    const repeat = key(decision("doNotOpen"), "keydown", {
      key: name,
      code: name,
      repeat: true,
    });
    expect(repeat.defaultPrevented).toBe(true);
  }
  expect(ondecide).not.toHaveBeenCalled();
  // Released, then pressed again: that one counts.
  key(card, "keyup", { key: "Escape", code: "Escape" });
  key(card, "keyup", { key: "Enter", code: "Enter" });
  const fresh = key(decision("doNotOpen"), "keydown", {
    key: "Escape",
    code: "Escape",
  });
  expect(fresh.defaultPrevented).toBe(true);
  expect(ondecide).toHaveBeenCalledExactlyOnceWith("doNotOpen");
});

test("the workspace's words cannot turn what follows around, and the way to the device is named", async () => {
  await show({
    ...question,
    name: "r1\u202E",
    forward: "web\u202E",
    through: ["10.0.0.1:22"],
  });
  expect(target.textContent).not.toContain("\u202E");
  expect(target.querySelector("h2")?.textContent).toContain("r1\\u{202E}");
  expect(target.textContent).toContain("10.0.0.7:22, through 10.0.0.1:22 to");
});
