// The Port forwards tab (#126): a host's forwards on a connection of their
// own, with no terminal. What it asks, lists and offers, and that nothing
// connects by itself.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ForwardsTab from "./ForwardsTab.svelte";
import type { ForwardConnectionEvent } from "./forwardConnections";
import type { ForwardStatus } from "./forwards.svelte";
import { profiles } from "./profiles.svelte";
import type { RemoteForwardQuestion } from "./session";
import { setViewOpener } from "./views";
import { fakeShell, pastCardHold, settle, type FakeShell } from "../test/shell";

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

async function connected() {
  await send({
    kind: "forwards",
    forwards: [listening(web, 8443), socks],
  });
  await send({ kind: "connected" });
}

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

test("a lost connection says why and connects again only when asked", async () => {
  await show();
  await connected();
  await send({
    kind: "lost",
    reason: "the device closed the connection",
    forwards: [web, socks],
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
  events[0]!.onmessage({ kind: "failed", reason: "late" });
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

test("a lock offers Unlock and drops the login typed in the tab", async () => {
  shell.answer("host_login", () => ({ kind: "prompt" }));
  await show();
  const form = find<HTMLElement>("[data-forwards-login]")!;
  const [username, password] = form.querySelectorAll("input");
  username!.value = "admin";
  username!.dispatchEvent(new Event("input"));
  password!.value = "typed secret";
  password!.dispatchEvent(new Event("input"));
  flushSync();
  form.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
  await settle();
  expect(shell.called("host_forwards_open")[0]!.args.credentials).toEqual({
    username: "admin",
    password: "typed secret",
  });
  await connected();

  profiles.vault = "locked";
  await shell.emit("vault-changed", "locked");
  await settle();
  // An open one stays open.
  expect(state().forwardsState).toBe("connected");
  await send({ kind: "lost", reason: "no answer", forwards: [web, socks] });
  expect(find("[data-forwards-vault-locked]")).not.toBeNull();
  find("[data-forwards-action=reconnect]")!.click();
  await settle();
  flushSync();
  // Not sent again: the login is asked.
  expect(shell.called("host_forwards_open")).toHaveLength(1);
  expect(find("[data-forwards-login]")).not.toBeNull();
});
