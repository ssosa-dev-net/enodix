import { expect, test } from "vitest";
import { looksLikeAddress } from "./address.svelte";

test("an IP address or a name with a dot is an address, a word is not", () => {
  for (const address of [
    "192.0.2.77",
    "2001:db8::1",
    "fe80::1%eth0",
    "router1.example.net",
  ])
    expect(looksLikeAddress(address), address).toBe(true);
  for (const other of [
    "",
    "192.0.2",
    "192.0.2.",
    "192.0.2.300",
    "mad-core-9",
    "theme dark",
    "router1.",
  ])
    expect(looksLikeAddress(other), other).toBe(false);
});
