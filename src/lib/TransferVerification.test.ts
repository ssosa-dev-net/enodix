// What the Files tab says of an upload's check on the device (#166):
// verified, not verified with the reason, failed with both checksums, and
// nothing when no check was asked for.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import TransferVerification from "./TransferVerification.svelte";
import type { ChecksumMismatch, Verification } from "./files";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function show(props: {
  verification?: Verification | null;
  mismatch?: ChecksumMismatch | null;
}): HTMLElement {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(TransferVerification, { target, props });
  flushSync();
  return target;
}

test("a verified upload says so, with the checksum", () => {
  const target = show({
    verification: { kind: "verified", algorithm: "MD5", hash: "ab".repeat(16) },
  });
  const mark = target.querySelector("[data-transfer-verification]");
  expect(mark?.getAttribute("data-transfer-verification")).toBe("verified");
  expect(mark?.textContent).toContain("Verified on the device");
  expect(mark?.textContent).toContain("MD5");
  expect(
    target.querySelector("[data-transfer-checksum=device]")?.textContent,
  ).toBe("ab".repeat(16));
});

test("an upload not verified says why and is not an error", () => {
  const target = show({
    verification: {
      kind: "notVerified",
      reason: "the platform frr has no checksum command",
    },
  });
  const mark = target.querySelector("[data-transfer-verification]");
  expect(mark?.getAttribute("data-transfer-verification")).toBe("not-verified");
  expect(mark?.textContent).toContain("Not verified on the device");
  expect(target.querySelector("[data-transfer-reason]")?.textContent).toBe(
    "the platform frr has no checksum command",
  );
});

test("a checksum that differs shows the file's value and the device's", () => {
  const target = show({
    mismatch: {
      algorithm: "SHA-256",
      sent: "a".repeat(64),
      device: "b".repeat(64),
    },
  });
  const mark = target.querySelector("[data-transfer-verification]");
  expect(mark?.getAttribute("data-transfer-verification")).toBe("failed");
  expect(
    target.querySelector("[data-transfer-checksum=sent]")?.textContent,
  ).toBe("a".repeat(64));
  expect(
    target.querySelector("[data-transfer-checksum=device]")?.textContent,
  ).toBe("b".repeat(64));
});

test("no check asked for shows nothing", () => {
  expect(
    show({ verification: { kind: "off" } }).querySelector(
      "[data-transfer-verification]",
    ),
  ).toBeNull();
  expect(show({}).querySelector("[data-transfer-verification]")).toBeNull();
});
