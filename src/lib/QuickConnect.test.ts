// The quick-connect form (#132): what it hands to `onconnect` for each mode
// (SSH with a password, a key file or the agent; telnet), and the choices
// that only make sense with a workspace open.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import { quickAddress } from "./address.svelte";
import QuickConnect from "./QuickConnect.svelte";
import type { QuickConnectTarget } from "./session";
import { rootAt } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function open(jumpHosts: { id: string; name: string }[] = []) {
  const onconnect = vi.fn<(target: QuickConnectTarget) => void>();
  component = mount(QuickConnect, {
    target: document.body,
    props: {
      name: "enodix",
      jumpHosts,
      workspace: jumpHosts.length > 0 ? rootAt("/a") : null,
      onconnect,
      onserial: () => {},
      onlocal: () => {},
    },
  });
  flushSync();
  return onconnect;
}

function mode(name: string) {
  document
    .querySelector<HTMLButtonElement>(`[data-quick-mode=${name}]`)!
    .click();
  flushSync();
}

function type(name: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(`[name=${name}]`)!;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function choose(name: string, value: string) {
  const select = document.querySelector<HTMLSelectElement>(`[name=${name}]`)!;
  select.value = value;
  select.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
}

function submit(selector: string) {
  document
    .querySelector<HTMLFormElement>(selector)!
    .dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  flushSync();
}

test("SSH with a password sends it as typed, with no jump host and the defaults", () => {
  const onconnect = open();
  type("host", " 10.0.0.1 ");
  type("username", "admin");
  type("password", "secret");
  submit("form");
  expect(onconnect).toHaveBeenCalledWith({
    protocol: "ssh",
    host: "10.0.0.1",
    port: 22,
    username: "admin",
    login: { kind: "password", password: "secret" },
    jumpHost: null,
    workspace: null,
    legacyCrypto: false,
    terminalType: "xterm-256color",
  });
});

test("a key file replaces the password, and the agent needs neither", () => {
  const onconnect = open();
  type("host", "10.0.0.1");
  type("username", "admin");
  type("password", "left behind");
  choose("login", "key");
  expect(document.querySelector("[name=password]")).toBeNull();
  type("key-file", "C:\\keys\\id_ed25519");
  submit("form");
  expect(onconnect.mock.calls[0][0]).toMatchObject({
    login: { kind: "key", keyFile: "C:\\keys\\id_ed25519" },
  });

  choose("login", "agent");
  expect(document.querySelector("[name=password]")).toBeNull();
  expect(document.querySelector("[name=key-file]")).toBeNull();
  submit("form");
  expect(onconnect.mock.calls[1][0]).toMatchObject({
    login: { kind: "agent" },
  });
});

test("legacy crypto and the terminal type go with the connection", () => {
  const onconnect = open();
  type("host", "10.0.0.1");
  type("username", "admin");
  const tick = document.querySelector<HTMLInputElement>(
    "[name=legacy-crypto]",
  )!;
  tick.click();
  flushSync();
  choose("terminal-type", "vt100");
  submit("form");
  expect(onconnect.mock.calls[0][0]).toMatchObject({
    legacyCrypto: true,
    terminalType: "vt100",
  });
});

test("the jump host is offered only with a workspace's hosts, and sent by id", () => {
  open();
  expect(document.querySelector("[name=jump-host]")).toBeNull();
  unmount(component!);
  component = null;
  document.body.innerHTML = "";

  const onconnect = open([
    { id: "Site/bastion.yaml", name: "bastion" },
    { id: "core.yaml", name: "core" },
  ]);
  const options = [
    ...document.querySelectorAll<HTMLOptionElement>("[name=jump-host] option"),
  ].map((option) => option.textContent?.trim());
  expect(options).toEqual(["None", "bastion", "core"]);
  type("host", "10.0.0.1");
  type("username", "admin");
  choose("jump-host", "Site/bastion.yaml");
  submit("form");
  expect(onconnect.mock.calls[0][0]).toMatchObject({
    jumpHost: "Site/bastion.yaml",
    workspace: "/a",
  });
});

test("telnet takes a host and a port, 23 unless changed", () => {
  const onconnect = open([{ id: "core.yaml", name: "core" }]);
  mode("telnet");
  expect(document.querySelector("[name=username]")).toBeNull();
  type("telnet-host", "console1");
  submit("[data-quick-telnet]");
  expect(onconnect).toHaveBeenLastCalledWith({
    protocol: "telnet",
    host: "console1",
    port: 23,
    jumpHost: null,
    workspace: null,
    terminalType: "xterm-256color",
  });

  type("telnet-port", "2001");
  choose("jump-host", "core.yaml");
  submit("[data-quick-telnet]");
  expect(onconnect).toHaveBeenLastCalledWith({
    protocol: "telnet",
    host: "console1",
    port: 2001,
    jumpHost: "core.yaml",
    workspace: "/a",
    terminalType: "xterm-256color",
  });
});

test("an address from the palette takes nothing filled in for another device", () => {
  const onconnect = open();
  type("host", "10.0.0.1");
  type("username", "admin");
  type("password", "secret");
  document.querySelector<HTMLInputElement>("[name=legacy-crypto]")!.click();
  flushSync();
  quickAddress.value = "10.0.0.2";
  flushSync();
  submit("form");
  expect(onconnect.mock.calls[0][0]).toMatchObject({
    host: "10.0.0.2",
    username: "admin",
    login: { kind: "password", password: "" },
    legacyCrypto: false,
  });
});
