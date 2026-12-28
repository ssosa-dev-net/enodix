// A host's address changed since its stored login last went there (#93):
// the pane's question before a stored password goes (Stop has the keys,
// Escape stops, only "Send it there" goes on), and the host-key card that
// says where the host was.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import AddressCheck from "./AddressCheck.svelte";
import HostKeyCheck from "./HostKeyCheck.svelte";
import type { AddressChange } from "./credentials";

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

const moved: AddressChange = {
  host: "r1.yaml",
  name: "r1",
  profile: "lab",
  was: { address: "10.0.0.1", port: 22 },
  now: { address: "203.0.113.9", port: 22 },
  sendsSecret: true,
  jumpHost: false,
};

function show(changes: AddressChange[]) {
  const ongo = vi.fn();
  const onstop = vi.fn();
  shown = mount(AddressCheck, { target, props: { changes, ongo, onstop } });
  flushSync();
  return { ongo, onstop };
}

const button = (name: string) =>
  target.querySelector<HTMLButtonElement>(`[data-address-check="${name}"]`)!;

test("it says where the host was and is now, and Stop has the keys", () => {
  const { ongo, onstop } = show([moved]);
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "r1 was 10.0.0.1 and is now 203.0.113.9",
  );
  expect(target.textContent).toContain("credential profile lab");
  expect(document.activeElement).toBe(button("stop"));

  button("stop").dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  expect(onstop).toHaveBeenCalledOnce();
  expect(ongo).not.toHaveBeenCalled();
});

test("characters that hide or turn the text are written out", () => {
  show([{ ...moved, name: "r1\u202E", profile: "lab\u200B" }]);
  const said = target.textContent!;
  expect(said).toContain("r1\\u{202E} was 10.0.0.1");
  expect(said).toContain("credential profile lab\\u{200B}");
  expect(said).not.toMatch(/[\u202E\u200B]/);
});

test("Send it there goes on once", () => {
  const { ongo } = show([moved]);
  button("go").click();
  flushSync();
  expect(ongo).toHaveBeenCalledOnce();
  expect(button("go").disabled).toBe(true);
});

test("a jump host's move and a port are said", () => {
  show([
    {
      ...moved,
      host: "bastion.yaml",
      name: "bastion",
      was: { address: "10.0.0.5", port: 22 },
      now: { address: "10.0.0.5", port: 2222 },
      jumpHost: true,
    },
  ]);
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "the jump host bastion was 10.0.0.5 port 22 and is now 10.0.0.5 port 2222",
  );
});

test("a serial console answered from the profile says its port (#131)", () => {
  show([
    {
      ...moved,
      was: { address: "COM3", port: 0 },
      now: { address: "COM4", port: 0 },
      way: "serial",
    },
  ]);
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "r1 was the serial port COM3 and is now the serial port COM4",
  );
});

test("a host new on this computer is asked about as such (#343)", () => {
  show([{ ...moved, was: null }]);
  expect(target.querySelector("h2")?.textContent).toBe(
    "Where the stored login goes changed since the last login",
  );
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "r1 at 203.0.113.9 is new on this computer: the login of the profile lab has not gone to it from here before",
  );
});

test("a host new on this computer says its way, jump hosts and proxy", () => {
  show([
    {
      ...moved,
      was: null,
      way: "telnet",
      now: {
        address: "203.0.113.9",
        port: 23,
        via: "socks5://198.51.100.7:1080",
        jumps: ["10.0.0.9"],
      },
    },
  ]);
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "r1 at 203.0.113.9 port 23 over telnet in clear through the jump host 10.0.0.9 and the proxy socks5://198.51.100.7:1080 is new on this computer: the login of the profile lab has not gone to it from here before",
  );
});

test("a typed password is named as one, beside a jump host's stored one", () => {
  show([
    { ...moved, profile: "" },
    { ...moved, host: "bastion.yaml", name: "bastion", jumpHost: true },
  ]);
  expect(target.querySelector("p")?.textContent).toMatch(
    /^The password you typed and the stored password of the credential profile lab would go where/,
  );
});

test("a proxy login's first use is asked about as such (#344)", () => {
  show([
    {
      ...moved,
      host: "corp-proxy",
      name: "corp-proxy",
      profile: "corp-proxy",
      was: null,
      now: { address: "http://proxy.example:3128", port: 3128 },
      way: "proxy",
    },
  ]);
  expect(target.querySelector("h2")?.textContent).toBe(
    "A proxy login would go to a proxy for the first time",
  );
  expect(target.querySelector("[data-address-change]")?.textContent).toBe(
    "the proxy login corp-proxy has not gone to a proxy from this computer before and would now go to the proxy http://proxy.example:3128",
  );
  expect(target.textContent).toContain(
    "The proxy login corp-proxy would go where it has not gone",
  );
  expect(target.textContent).not.toContain("credential profile");
});

test("the host-key card says the host moved", () => {
  shown = mount(HostKeyCheck, {
    target,
    props: {
      question: {
        id: 1,
        host: "203.0.113.9",
        port: 22,
        key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
        stored: [],
        certificate: null,
        moved: "r1 was 10.0.0.1 and is now 203.0.113.9",
      },
      ready: true,
      ondecide: () => {},
    },
  });
  flushSync();
  expect(target.querySelector("[data-host-key-moved]")?.textContent).toContain(
    "r1 was 10.0.0.1 and is now 203.0.113.9",
  );
});

test("the host-key card of a host that did not move says nothing of it", () => {
  shown = mount(HostKeyCheck, {
    target,
    props: {
      question: {
        id: 1,
        host: "10.0.0.1",
        port: 22,
        key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
        stored: [],
        certificate: null,
        moved: null,
      },
      ready: true,
      ondecide: () => {},
    },
  });
  flushSync();
  expect(target.querySelector("[data-host-key-moved]")).toBeNull();
});

test("letters that look like others are said in plain ones", () => {
  show([
    {
      ...moved,
      now: { ...moved.now, address: "core.ex\u0430mple.net", via: null },
    },
  ]);
  expect(target.querySelector("[data-address-change]")?.textContent).toContain(
    "core.ex\u0430mple.net (in plain letters core.xn--exmple-4nf.net)",
  );
});
