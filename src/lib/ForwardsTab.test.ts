// The Port forwards tab (#126): a host's forwards on a connection of their
// own, with no terminal. What it asks, lists and offers, and that nothing
// connects by itself.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ForwardsTab from "./ForwardsTab.svelte";
import type { ForwardConnectionEvent } from "./forwardConnections";
import type { ForwardStatus } from "./forwards.svelte";
import { inventory } from "./inventory.svelte";
import { profiles } from "./profiles.svelte";
import type { RemoteForwardQuestion } from "./session";
import { setViewOpener } from "./views";
import { fakeShell, pastCardHold, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<ForwardConnectionEvent>[];
let planned: ForwardStatus[];

const web: ForwardStatus = {
  name: "web",
  spec: "L 8443:10.0.0.1:443",
  lastFailure: null,
  state: "stopped",
};
const socks: ForwardStatus = {
  name: "socks",
  spec: "D 1080",
  lastFailure: null,
  own: true,
  state: "stopped",
};
const listening = (status: ForwardStatus, port: number): ForwardStatus => ({
  ...status,
  connections: 0,
  state: "listening",
  address: "127.0.0.1",
  port,
});

const question: RemoteForwardQuestion = {
  id: 7,
  name: "r1",
  host: "10.0.0.7",
  port: 22,
  through: [],
  forward: "web",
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

beforeEach(() => {
  shell = fakeShell();
  events = [];
  planned = [web, socks];
  shell.answer("host_forwards_planned", () => planned);
  shell.answer("host_forwards_open", (args) => {
    events.push(args.onEvent as Channel<ForwardConnectionEvent>);
    return events.length;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  profiles.vault = "off";
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

async function show() {
  shown = mount(ForwardsTab, { target, props: { host: "r1" } });
  await settle();
  flushSync();
}

/** What the shell sends on the latest connection's channel. */
async function send(event: ForwardConnectionEvent) {
  events[events.length - 1]!.onmessage(event);
  await settle();
  flushSync();
}

const find = <T extends Element = HTMLButtonElement>(selector: string) =>
  target.querySelector<T>(selector);
const row = (name: string) =>
  find<HTMLElement>(`[data-forward-row=${name}]`)!.textContent!.replace(
    /\s+/g,
    " ",
  );
const state = () => find<HTMLElement>("[data-view=forwards]")!.dataset;

async function connected(kept = false) {
  await send({
    kind: "forwards",
    forwards: [listening(web, 8443), socks],
  });
  await send({ kind: "connected", kept });
}

/** Types a login into the tab's form and sends it. */
async function logIn() {
  const form = find<HTMLElement>("[data-forwards-login]")!;
  const [username, password] = form.querySelectorAll("input");
  username!.value = "admin";
  username!.dispatchEvent(new Event("input"));
  password!.value = "typed secret";
  password!.dispatchEvent(new Event("input"));
  flushSync();
  form.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
  await settle();
  flushSync();
}

/** Clicks what matches `selector`. */
async function click(selector: string) {
  find(selector)!.click();
  await settle();
  flushSync();
}

const lost = (kept = true) =>
  send({ kind: "lost", reason: "no answer", forwards: [web, socks], kept });
const reconnect = "[data-forwards-action=reconnect]";
/** The logins the shell was asked to connect with. */
const credentials = () =>
  shell.called("host_forwards_open").map((call) => call.args.credentials);

test("it connects as it opens, asks about a forward and lists each with its state", async () => {
  await show();
  expect(shell.called("host_forwards_open")[0]!.args).toMatchObject({
    host: "r1",
    credentials: null,
    before: null,
  });
  expect(state().forwardsState).toBe("connecting");
  expect(row("web")).toContain("Not open");
  // Nothing to stop or start before it is connected.
  expect(find("[data-forward-start]")).toBeNull();

  await send({ kind: "forward", question });
  await pastCardHold();
  flushSync();
  const open = find("[data-decision=openThisSession]")!;
  expect(open.textContent?.trim()).toBe("Open for this tab");
  expect(find("[data-decision=doNotOpen]")!.textContent?.trim()).toBe(
    "Leave it closed",
  );
  open.click();
  await settle();
  expect(shell.called("host_forwards_decide")[0]!.args).toEqual({
    id: 1,
    question: 7,
    spec: "L 8443:10.0.0.1:443",
    decision: "openThisSession",
  });

  await connected();
  expect(find("[data-forwards-status]")!.textContent).toContain("1 of 2 open");
  expect(row("web")).toContain(
    "127.0.0.1:8443 reaches 10.0.0.1 port 443 (0 connections open)",
  );
  expect(row("socks")).toContain("(yours)");
  expect(row("socks")).toContain("Stopped");
});

test("a forward stops and starts, and a failed one says why", async () => {
  await show();
  await connected();
  find("[data-forward-stop=web]")!.click();
  find("[data-forward-start=socks]")!.click();
  await settle();
  expect(shell.called("host_forwards_stop")[0]!.args).toEqual({
    id: 1,
    name: "web",
  });
  expect(shell.called("host_forwards_start")[0]!.args).toEqual({
    id: 1,
    name: "socks",
  });

  await send({
    kind: "forwards",
    forwards: [
      web,
      { ...socks, state: "failed", reason: "port 1080 is in use" },
    ],
  });
  expect(row("web")).toContain("Stopped");
  expect(row("socks")).toContain("Not open: port 1080 is in use");
  expect(find("[data-forward-start=socks]")).not.toBeNull();
});

test("a remote forward the device has not answered says so, with nothing to press", async () => {
  const back: ForwardStatus = {
    name: "back",
    spec: "R 8080:127.0.0.1:80",
    lastFailure: null,
    state: "waiting",
  };
  await show();
  await send({ kind: "forwards", forwards: [listening(web, 8443), back] });
  await send({ kind: "connected", kept: false });
  expect(row("back")).toContain("Waiting for the device to answer");
  expect(find("[data-forward-row=back] button")).toBeNull();
  // The others are used meanwhile.
  expect(find("[data-forward-stop=web]")).not.toBeNull();

  await send({
    kind: "forwards",
    forwards: [
      listening(web, 8443),
      { ...back, state: "failed", reason: "no answer within 15 s" },
    ],
  });
  expect(row("back")).toContain("Not open: no answer within 15 s");
  expect(find("[data-forward-start=back]")).not.toBeNull();
});

test("what the login waits for is shown while it does, and can be given up", async () => {
  await show();
  const waits = () => find<HTMLElement>("[data-waits-for]");
  expect(waits()).toBeNull();
  await send({
    kind: "waiting",
    text: "touch your security key (id_ed25519_sk) for 10.0.0.7",
  });
  expect(waits()!.textContent).toContain(
    "Touch your security key (id_ed25519_sk) for 10.0.0.7.",
  );
  find("[data-waits-for-cancel]")!.click();
  await settle();
  expect(shell.called("host_forwards_cancel")).toHaveLength(1);
  await send({ kind: "waiting", text: null });
  expect(waits()).toBeNull();

  // A login that ended takes it off, whatever it said last.
  await send({ kind: "waiting", text: "touch your security key" });
  await send({
    kind: "failed",
    reason: "the request was cancelled",
    kept: true,
  });
  expect(waits()).toBeNull();
});

test("what a login says of two hosts stays, each once (#497)", async () => {
  await show();
  const bastion = "the jump host bastion took SHA-1";
  for (const text of [bastion, "this device took SHA-1", bastion])
    await send({ kind: "notice", text });
  await connected();
  expect(find("[data-forwards-notice]")?.textContent).toBe(
    `${bastion}; this device took SHA-1`,
  );
});

test("a lost connection says why and connects again only when asked", async () => {
  await show();
  await connected();
  await send({
    kind: "lost",
    reason: "the device closed the connection",
    forwards: [web, socks],
    kept: false,
  });
  expect(find("[data-forwards-lost]")!.textContent).toContain(
    "The connection was lost, and every forward with it: the device closed the connection.",
  );
  expect(row("web")).toContain("Not open");
  expect(find("[data-forward-start]")).toBeNull();
  expect(shell.called("host_forwards_open")).toHaveLength(1);

  find("[data-forwards-action=reconnect]")!.click();
  await settle();
  // In place of the first one, whose answers go on counting.
  expect(shell.called("host_forwards_open")[1]!.args.before).toBe(1);

  // A late event of the first connection changes nothing.
  events[0]!.onmessage({ kind: "failed", reason: "late", kept: false });
  flushSync();
  expect(state().forwardsState).toBe("connecting");
});

test("closing the tab closes its connection", async () => {
  await show();
  await connected();
  unmount(shown!);
  shown = null;
  await settle();
  expect(shell.called("host_forwards_close").map((call) => call.args)).toEqual([
    { id: 1 },
  ]);
});

test("a host with no forwards leads to its editor, and connects to nothing", async () => {
  planned = [];
  const opened = vi.fn();
  setViewOpener(opened);
  await show();
  expect(state().forwardsState).toBe("none");
  expect(shell.called("host_forwards_open")).toHaveLength(0);
  expect(shell.called("host_login")).toHaveLength(0);
  find("[data-forwards-action=edit-host]")!.click();
  expect(opened).toHaveBeenCalledWith({ view: "host", subject: "r1" });

  // Added meanwhile.
  planned = [web];
  find("[data-forwards-action=look-again]")!.click();
  await settle();
  expect(shell.called("host_forwards_open")).toHaveLength(1);
});

test("a host not reached over SSH is refused before a login is asked", async () => {
  shell.answer("host_forwards_planned", () => {
    throw "r1 is reached over raw TCP, and port forwards go over SSH";
  });
  await show();
  expect(find("[data-forwards-failed]")!.textContent).toContain(
    "raw TCP, and port forwards go over SSH",
  );
  expect(shell.called("host_login")).toHaveLength(0);
});

test("what it asks for the host says the workspace it was opened in", async () => {
  inventory.workspace = workspaceView("/ws", [{ id: "r1" }]);
  try {
    await show();
  } finally {
    inventory.workspace = null;
  }
  const asked = { workspace: "/ws", host: "r1" };
  expect(shell.called("host_forwards_planned")[0]!.args).toEqual(asked);
  expect(shell.called("host_login")[0]!.args).toEqual({
    workspace: "/ws",
    id: "r1",
    protocol: "ssh",
  });
  expect(shell.called("host_forwards_open")[0]!.args).toMatchObject(asked);
});

test("a login is typed where the policy keeps the saved one from being used", async () => {
  const why = "your organisation requires the vault, and it is off";
  shell.answer("host_login", () => ({ kind: "withheld", profile: "lab", why }));
  await show();
  expect(find("[data-forwards-login]")!.textContent).toContain(
    `The credential profile lab is not used: ${why}.`,
  );
  await logIn();
  expect(credentials()).toEqual([
    { username: "admin", password: "typed secret" },
  ]);
});

test("a lock offers Unlock and drops the login typed in the tab", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  await logIn();
  expect(credentials()).toEqual([
    { username: "admin", password: "typed secret" },
  ]);
  await connected(true);

  profiles.vault = "locked";
  await shell.emit("vault-changed", "locked");
  await settle();
  // An open one stays open.
  expect(state().forwardsState).toBe("connected");
  await lost(false);
  expect(find("[data-forwards-vault-locked]")).not.toBeNull();
  find("[data-forwards-action=reconnect]")!.click();
  await settle();
  flushSync();
  // Not sent again: the login is asked.
  expect(shell.called("host_forwards_open")).toHaveLength(1);
  expect(find("[data-forwards-login]")).not.toBeNull();
});

test("a login refused later is asked again, not sent again", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  await logIn();
  await connected(true);
  await lost();
  // The core kept it: connecting again asks nothing.
  await click(reconnect);
  expect(credentials()).toHaveLength(2);
  expect(find("[data-forwards-login]")).toBeNull();

  await send({ kind: "failed", reason: "authentication failed", kept: false });
  await click(reconnect);
  expect(credentials()).toHaveLength(2);
  const inputs = target.querySelectorAll<HTMLInputElement>(
    "[data-forwards-login] input",
  );
  expect([...inputs].map((input) => input.value)).toEqual(["admin", ""]);
  expect(document.activeElement).toBe(inputs[1]);
});

test("a device not reached leaves the typed login for the next try", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  await logIn();
  await send({ kind: "failed", reason: "no route", kept: true });
  await click(reconnect);
  expect(find("[data-forwards-login]")).toBeNull();
  // Typed once: the page does not hold the password.
  expect(credentials()).toEqual([
    { username: "admin", password: "typed secret" },
    null,
  ]);
});

test("a connection lost while its forwards open keeps the typed login too", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  await logIn();
  await send({ kind: "forwards", forwards: [listening(web, 8443), socks] });
  // It never said it was connected.
  await lost();
  await click(reconnect);
  expect(find("[data-forwards-login]")).toBeNull();
  expect(credentials()).toHaveLength(2);
  expect(credentials()[1]).toBeNull();
});

test("the typed login goes to a new address only after the card's yes", async () => {
  const change = {
    host: "r1",
    name: "r1",
    profile: "",
    was: { address: "10.0.0.7", port: 22 },
    now: { address: "203.0.113.9", port: 22 },
    sendsSecret: true,
    jumpHost: false,
  };
  shell.answer("host_login", () => ({ kind: "prompt" }));
  shell.answer("host_forwards_open", (args) => {
    if (args.before !== null && !(args.confirmed as unknown[]).length)
      throw {
        reason: "r1 was 10.0.0.7 and is now 203.0.113.9",
        confirm: { host: "r1", changes: [change] },
      };
    events.push(args.onEvent as Channel<ForwardConnectionEvent>);
    return events.length;
  });
  await show();
  await logIn();
  await connected(true);
  await lost();

  await click(reconnect);
  expect(find("[data-address-check]")!.textContent).toContain(
    "The password you typed would go where it has not gone",
  );
  await click("[data-address-check=stop]");
  expect(find("[data-address-check]")).toBeNull();
  expect(find("[data-forwards-reason]")!.textContent).toContain(
    "r1 was 10.0.0.7 and is now 203.0.113.9",
  );

  // Asked again, of the same connection.
  await click(reconnect);
  await click("[data-address-check=go]");
  const calls = shell.called("host_forwards_open").slice(1);
  expect(calls.map((call) => [call.args.before, call.args.confirmed])).toEqual([
    [1, []],
    [1, []],
    [1, [change]],
  ]);
  // No stored login goes there: nothing is kept for one.
  expect(shell.called("login_address_accept")).toHaveLength(0);
  expect(state().forwardsState).toBe("connecting");
});

test("a forward open while another still waits shows so, with Stop", async () => {
  await show();
  await send({ kind: "forwards", forwards: [listening(web, 8443), socks] });
  expect(state().forwardsState).toBe("connecting");
  expect(find("[data-forwards-status]")!.textContent).toContain(
    "Opening the forwards, 1 of 2 open",
  );
  expect(find("[data-forward-start]")).toBeNull();
  await click("[data-forward-stop=web]");
  expect(shell.called("host_forwards_stop")[0]!.args).toEqual({
    id: 1,
    name: "web",
  });
});
