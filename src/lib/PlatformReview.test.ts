// What the user approves is what is sent (#89): invisible and bidi
// characters are written out, and a changed definition shows what it
// changes, cleared values included.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import PlatformReview from "./PlatformReview.svelte";
import { visible } from "./visible";
import type { PlatformDefinition } from "./workspace";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

test("invisible and bidi characters are written out, other text is kept", () => {
  expect(visible("en\u200Bable")).toBe("en\\u{200B}able");
  expect(visible("terminal length 0\u202E")).toBe("terminal length 0\\u{202E}");
  expect(visible("show run\u2028reload")).toBe("show run\\u{2028}reload");
  expect(visible("tag\u{E0041}")).toBe("tag\\u{E0041}");
  expect(visible("Größe  flash:")).toBe("Größe  flash:");
  expect(visible("a\tb\nc")).toBe("a\tb\nc");
  // Blank-looking letters and marks, and variation selectors (re-review).
  for (const [c, written] of [
    ["\u034F", "\\u{034F}"],
    ["\u115F", "\\u{115F}"],
    ["\u3164", "\\u{3164}"],
    ["\uFFA0", "\\u{FFA0}"],
    ["\u2800", "\\u{2800}"],
    ["\uFE0F", "\\u{FE0F}"],
    ["\u{E0100}", "\\u{E0100}"],
    // What a device's line editor or a terminal acts on.
    ["\u0015", "\\u{0015}"],
    ["\b", "\\u{0008}"],
    ["\u001B", "\\u{001B}"],
    ["\r", "\\u{000D}"],
    ["\u007F", "\\u{007F}"],
    ["\u009B", "\\u{009B}"],
  ]) {
    expect(visible(`show${c}run`)).toBe(`show${written}run`);
  }
});

const EOS: PlatformDefinition = {
  name: "eos",
  otherNames: ["arista_eos"],
  prompt: "[>#]",
  disablePaging: "terminal length 0",
  privilegeCommand: "enable",
  privilegePrompt: "(?i)password:",
  showConfig: "show running-config",
  ignoredLines: "^!",
  errorPatterns: null,
  pagerPattern: null,
  quietTimeout: null,
  commandTimeout: null,
  checksumCommand: null,
  checksumAlgorithm: null,
  fileFolder: "/mnt/flash",
  guardedCommands: null,
};

test("a changed definition says what it changes from the built-in one", () => {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(PlatformReview, {
    target,
    props: {
      platform: {
        definition: {
          ...EOS,
          privilegeCommand: null,
          showConfig: "show run\u200B",
        },
        source: "changed",
        digest: "00".repeat(32),
        builtIn: EOS,
      },
    },
  });
  flushSync();
  const field = (key: string) =>
    target.querySelector<HTMLElement>(`[data-platform-field=${key}]`)!;
  // Cleared: still listed, with the built-in value.
  expect(field("privilegeCommand").dataset.platformChanged).toBe("true");
  expect(field("privilegeCommand").textContent).toContain("cleared");
  expect(field("privilegeCommand").textContent).toContain("enable");
  expect(field("showConfig").textContent).toContain("show run\\u{200B}");
  expect(field("showConfig").textContent).toContain("show running-config");
  // Unchanged values say nothing more.
  expect(field("disablePaging").dataset.platformChanged).toBe("false");
  expect(field("disablePaging").querySelector("[data-platform-built-in]")).toBe(
    null,
  );
});

test("the checksum command an upload is checked with is shown for approval (#166)", () => {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(PlatformReview, {
    target,
    props: {
      platform: {
        definition: {
          ...EOS,
          checksumCommand: "bash sha256sum {path}",
          checksumAlgorithm: "sha256",
        },
        source: "workspace",
        digest: "00".repeat(32),
      },
    },
  });
  flushSync();
  const field = (key: string) =>
    target.querySelector<HTMLElement>(`[data-platform-field=${key}]`)!;
  expect(field("checksumCommand").textContent).toContain(
    "bash sha256sum {path}",
  );
  expect(field("checksumAlgorithm").textContent).toContain("sha256");
});
