// The host-key card for the system ssh tab's cases (#129): a host trusted
// only through a certificate authority that presented a plain key, and a
// host name a key cannot be remembered for.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import HostKeyCheck from "./HostKeyCheck.svelte";
import type { HostKeyQuestion } from "./session";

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

const question: HostKeyQuestion = {
  id: 1,
  host: "10.0.0.7",
  port: 22,
  key: { algorithm: "ssh-rsa", fingerprint: "SHA256:abc" },
  stored: [],
  certificate: null,
  moved: null,
};

async function show(asked: HostKeyQuestion) {
  const ondecide = vi.fn();
  shown = mount(HostKeyCheck, {
    target,
    props: { question: asked, ready: true, ondecide },
  });
  flushSync();
  await tick();
  return ondecide;
}

const decision = (name: string) =>
  target.querySelector<HTMLButtonElement>(`[data-decision=${name}]`);

test("a plain key where a certificate was expected is warned of on its own, and Cancel has the keys", async () => {
  await show({ ...question, unvouched: true });
  const warning = target.querySelector("[data-host-key-unvouched]");
  expect(warning?.textContent).toContain("certificate authority");
  expect(warning?.textContent).toContain("plain key");
  // Not the message for a certificate that was not accepted.
  expect(target.querySelector("[data-host-certificate]")).toBeNull();
  expect(target.textContent).not.toContain("also presented");
  expect(document.activeElement).toBe(decision("cancel"));
});

test("a host whose key cannot be remembered is offered Trust once only", async () => {
  const ondecide = await show({
    ...question,
    host: "r1,core1",
    cannotRemember:
      '"r1,core1" is not a host name or address that can be remembered',
  });
  expect(decision("trustAndRemember")).toBeNull();
  expect(
    target.querySelector("[data-host-key-not-rememberable]")?.textContent,
  ).toContain("for this connection only");
  expect(document.activeElement).toBe(decision("trustOnce"));
  decision("trustOnce")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustOnce");
});

test("an ordinary first key offers both, and Trust and remember has the keys", async () => {
  await show(question);
  expect(decision("trustAndRemember")).not.toBeNull();
  expect(target.querySelector("[data-host-key-unvouched]")).toBeNull();
  expect(target.querySelector("[data-host-key-not-rememberable]")).toBeNull();
  expect(document.activeElement).toBe(decision("trustAndRemember"));
});

test("a telnet device's untrusted TLS certificate is shown as a certificate, with its fingerprint and why (#133)", async () => {
  const ondecide = await show({
    ...question,
    port: 992,
    key: { algorithm: "TLS certificate", fingerprint: "SHA256:AB:CD" },
    tls: "it is self-signed, or signed by a certificate authority this computer does not trust",
  });
  const card = target.querySelector("[data-tls-certificate]");
  expect(card).not.toBeNull();
  expect(card?.getAttribute("aria-label")).toBe("Untrusted TLS certificate");
  expect(target.querySelector("h2")?.textContent).toBe(
    "Untrusted certificate for 10.0.0.7:992",
  );
  expect(target.querySelector("[data-tls-reason]")?.textContent).toContain(
    "it is self-signed",
  );
  expect(
    target.querySelector("[data-fingerprint=presented]")?.textContent,
  ).toBe("SHA256:AB:CD");
  // Not the SSH wording.
  expect(target.textContent).not.toContain("host key");
  decision("trustAndRemember")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustAndRemember");
});

test("an SSH host key is never shown as a certificate", async () => {
  await show(question);
  expect(target.querySelector("[data-tls-certificate]")).toBeNull();
});
