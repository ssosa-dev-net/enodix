// The card of a failed algorithm negotiation, for a group exchange whose
// group the session refused (#83): it names the size the device sent and
// what would help, and offers the system ssh client for a group too small
// even with legacy crypto on.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test } from "vitest";
import NegotiationFailure from "./NegotiationFailure.svelte";
import type { NegotiationFailure as Failure } from "./session";
import { settle } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

const offered = {
  keyExchange: ["diffie-hellman-group-exchange-sha256"],
  hostKey: ["ssh-ed25519"],
  cipher: ["aes128-ctr"],
  mac: ["hmac-sha2-256"],
};

function show(failure: Partial<Failure>) {
  component = mount(NegotiationFailure, {
    target: document.body,
    props: {
      failure: {
        jumpHost: null,
        kind: "keyExchange",
        offered,
        version: "SSH-2.0-OldDevice_1.0",
        legacyCrypto: false,
        legacyCryptoWouldHelp: false,
        unsupported: null,
        refusedGroupSize: null,
        notAllowed: false,
        needsOutdated: false,
        ...failure,
      },
      ondismiss: () => {},
      onsystemssh: () => {},
    },
  });
  flushSync();
}

const card = () => document.querySelector("[data-negotiation-failure]");
const heading = () => card()?.querySelector("h2")?.textContent?.trim();
const advice = () => card()?.querySelector("[data-advice]")?.textContent;
const systemSsh = () => card()?.querySelector("[data-system-ssh]");

describe("a refused key-exchange group", () => {
  test("of 2048 bits says legacy crypto would help", () => {
    show({ refusedGroupSize: 2048, legacyCryptoWouldHelp: true });
    expect(card()?.getAttribute("data-negotiation-failure")).toBe(
      "legacy-would-help",
    );
    expect(heading()).toBe("The device sent a 2048-bit key-exchange group");
    expect(advice()).toContain("Turning on Legacy crypto would help");
    expect(systemSsh()).toBeNull();
  });

  test("of 1024 bits says legacy crypto would help where a fixed group is offered too (#130)", () => {
    show({ refusedGroupSize: 1024, legacyCryptoWouldHelp: true });
    expect(card()?.getAttribute("data-negotiation-failure")).toBe(
      "legacy-would-help",
    );
    expect(advice()).toContain("a fixed group of 2048 bits");
    expect(advice()).toContain("Turning on Legacy crypto would help");
    expect(systemSsh()).toBeNull();
  });

  test("of 1024 bits offers the system ssh client", () => {
    show({
      refusedGroupSize: 1024,
      legacyCrypto: true,
      unsupported: "keyExchange",
    });
    expect(card()?.getAttribute("data-negotiation-failure")).toBe(
      "unsupported",
    );
    expect(heading()).toBe("The device sent a 1024-bit key-exchange group");
    expect(advice()).toContain(
      "Even with legacy crypto on, groups smaller than 2048 bits are refused",
    );
    expect(systemSsh()).not.toBeNull();
  });

  test("from a jump host names it", () => {
    show({
      jumpHost: "jump01",
      refusedGroupSize: 1024,
      unsupported: "keyExchange",
    });
    expect(heading()).toBe(
      "The jump host jump01 sent a 1024-bit key-exchange group",
    );
    expect(advice()).toContain("Legacy crypto would not help");
    // The system ssh goes through the app's own connection to the jump
    // host (#129), which would fail the same way: not offered.
    expect(systemSsh()).toBeNull();
  });

  test("leaves other failures as they were", () => {
    show({ kind: "mac", unsupported: "mac" });
    // The device's own failure offers it, behind jump hosts or not (#129).
    expect(systemSsh()).not.toBeNull();
    expect(heading()).toBe("No MAC algorithm in common with the device");
    expect(advice()).toContain(
      "none of the MAC algorithms it offers is supported",
    );
  });
});

describe("Copy (#130)", () => {
  const button = () =>
    card()!.querySelector<HTMLButtonElement>("[data-copy-offer]")!;
  const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  afterEach(() => {
    if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
    else Reflect.deleteProperty(navigator, "clipboard");
  });

  async function copied(): Promise<string[]> {
    const texts: string[] = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (text: string) => void texts.push(text) },
    });
    button().click();
    await settle();
    flushSync();
    return texts;
  }

  test("copies what a report needs, without the name of a jump host", async () => {
    show({ jumpHost: "jump01", kind: "mac", unsupported: "mac" });
    expect(card()!.querySelector("[data-ssh-version]")?.textContent).toContain(
      "SSH-2.0-OldDevice_1.0",
    );
    expect(await copied()).toEqual([
      [
        "SSH version: SSH-2.0-OldDevice_1.0",
        "Nothing in common for: MAC",
        "Legacy crypto: off",
        "Key exchange offered: diffie-hellman-group-exchange-sha256",
        "Host key offered: ssh-ed25519",
        "Cipher offered: aes128-ctr",
        "MAC offered: hmac-sha2-256",
      ].join("\n"),
    ]);
    expect(button().textContent).toBe("Copied");
  });

  test("says what is not known, and copies nothing that cannot be printed", async () => {
    show({
      version: null,
      refusedGroupSize: 1024,
      legacyCrypto: true,
      offered: {
        keyExchange: ["old\n\u001b[31m-kex", "b"],
        hostKey: [],
        cipher: [],
        mac: [],
      },
    });
    expect(await copied()).toEqual([
      [
        "SSH version: unknown",
        "Key-exchange group refused: 1024 bits",
        "Legacy crypto: on",
        "Key exchange offered: old[31m-kex, b",
        "Host key offered: unknown",
        "Cipher offered: unknown",
        "MAC offered: unknown",
      ].join("\n"),
    ]);
  });
});

describe("under a policy that allows no outdated algorithms (#176)", () => {
  test("neither legacy crypto nor the system ssh is offered", () => {
    // What the core sends: the switch would not help, as it is not allowed.
    show({ notAllowed: true, needsOutdated: true, unsupported: "mac" });
    expect(card()?.getAttribute("data-negotiation-failure")).toBe(
      "not-allowed",
    );
    expect(advice()).toBe(
      "It needs outdated algorithms, which your organisation does not allow.",
    );
    expect(systemSsh()).toBeNull();
  });

  test("a device with nothing outdated is not blamed on the policy", () => {
    show({ notAllowed: true, kind: "mac", unsupported: "mac" });
    expect(card()?.getAttribute("data-negotiation-failure")).toBe(
      "unsupported",
    );
    expect(advice()).toBe("None of the MAC algorithms it offers is supported.");
    expect(systemSsh()).toBeNull();
  });
});
