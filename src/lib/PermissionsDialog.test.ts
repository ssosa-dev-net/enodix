// Permissions… on a device entry (#167): the mode the device says as a grid
// and as octal, a new mode set through the shell, a production host asked
// first, and the device's refusal shown in place.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import PermissionsDialog from "./PermissionsDialog.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { Permissions } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

const MODE_644: Permissions = {
  mode: 0o644,
  text: "rw-r--r--",
  octal: "0644",
  owner: "1000",
  group: "1000",
  kind: "file",
};

beforeEach(() => {
  shell = fakeShell();
  shell.answer("files_permissions", () => MODE_644);
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

async function open(production = false) {
  const onchanged = vi.fn();
  const onclose = vi.fn();
  shown = mount(PermissionsDialog, {
    target,
    props: {
      id: 3,
      folder: "/flash",
      entry: "running.cfg",
      name: "r1",
      production,
      onchanged,
      onclose,
    },
  });
  await settle();
  flushSync();
  return { onchanged, onclose };
}

const octal = () =>
  target.querySelector<HTMLInputElement>("[data-files-permissions-octal]")!;
const bit = (name: string) =>
  target.querySelector<HTMLInputElement>(
    `[data-files-permissions-bit=${name}]`,
  )!;
const apply = () =>
  target.querySelector<HTMLButtonElement>(
    "[data-files-permissions-action=apply]",
  )!;

async function type(value: string) {
  octal().value = value;
  octal().dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  flushSync();
}

test("it asks the device and shows the mode as a grid and octal, with owner and group", async () => {
  await open();
  expect(shell.called("files_permissions")[0]!.args).toEqual({
    id: 3,
    folder: "/flash",
    name: "running.cfg",
  });
  expect(octal().value).toBe("0644");
  expect(bit("owner-read").checked).toBe(true);
  expect(bit("owner-write").checked).toBe(true);
  expect(bit("owner-execute").checked).toBe(false);
  expect(bit("group-read").checked).toBe(true);
  expect(bit("group-write").checked).toBe(false);
  expect(bit("others-read").checked).toBe(true);
  expect(
    target.querySelector("[data-files-permissions-text]")!.textContent,
  ).toBe("rw-r--r--");
  const owner = target.querySelector("[data-files-permissions-owner]")!;
  expect(owner.textContent).toContain("Owner 1000");
  expect(owner.textContent).toContain("not changed");
  // Nothing to set until the mode differs.
  expect(apply().disabled).toBe(true);
});

test("ticking a box changes the octal and typing octal changes the boxes", async () => {
  await open();
  bit("owner-execute").click();
  await settle();
  flushSync();
  expect(octal().value).toBe("0744");
  await type("0600");
  expect(bit("group-read").checked).toBe(false);
  expect(bit("others-read").checked).toBe(false);
  expect(bit("owner-write").checked).toBe(true);
});

test("a mode that is not octal is refused in place and cannot be set", async () => {
  await open();
  await type("0999");
  expect(
    target.querySelector("[data-files-permissions-invalid]"),
  ).not.toBeNull();
  expect(apply().disabled).toBe(true);
});

test("Set permissions sends the mode and reports what the device holds", async () => {
  const now: Permissions = {
    ...MODE_644,
    mode: 0o600,
    text: "rw-------",
    octal: "0600",
  };
  shell.answer("files_set_permissions", () => now);
  const { onchanged } = await open();
  await type("600");
  apply().click();
  await settle();
  expect(shell.called("files_set_permissions")[0]!.args).toEqual({
    id: 3,
    folder: "/flash",
    name: "running.cfg",
    mode: 0o600,
  });
  expect(onchanged).toHaveBeenCalledWith("running.cfg", now);
});

test("up to three digits keep the device's setuid, setgid and sticky bits; four set the whole mode", async () => {
  shell.answer("files_permissions", () => ({
    ...MODE_644,
    mode: 0o1644,
    octal: "1644",
  }));
  shell.answer("files_set_permissions", () => MODE_644);
  await open();
  await type("600");
  apply().click();
  await settle();
  expect(shell.called("files_set_permissions")[0]!.args.mode).toBe(0o1600);
  await type("0600");
  apply().click();
  await settle();
  expect(shell.called("files_set_permissions")[1]!.args.mode).toBe(0o600);
});

test("a production host asks first, Back focused, and sets nothing before the yes", async () => {
  shell.answer("files_set_permissions", () => MODE_644);
  const { onchanged } = await open(true);
  expect(
    target
      .querySelector("[data-files-permissions]")!
      .getAttribute("data-environment"),
  ).toBe("production");
  await type("0600");
  apply().click();
  await settle();
  flushSync();
  expect(
    target.querySelector("[data-files-permissions-production]")!.textContent,
  ).toContain("r1 is a production host");
  expect(shell.called("files_set_permissions")).toHaveLength(0);
  expect(document.activeElement).toBe(
    target.querySelector("[data-files-permissions-action=cancel]"),
  );
  apply().click();
  await settle();
  expect(shell.called("files_set_permissions")).toHaveLength(1);
  expect(onchanged).toHaveBeenCalled();
});

test("the device's refusal shows in the dialog, which stays open", async () => {
  shell.answer("files_set_permissions", () => {
    throw "permission denied: /flash/running.cfg";
  });
  const { onchanged, onclose } = await open();
  await type("0600");
  apply().click();
  await settle();
  flushSync();
  expect(
    target.querySelector("[data-files-permissions-error]")!.textContent,
  ).toContain("permission denied");
  expect(onchanged).not.toHaveBeenCalled();
  expect(onclose).not.toHaveBeenCalled();
});

test("over SCP the device says there is no SFTP and nothing can be set", async () => {
  shell.answer("files_permissions", () => {
    throw "this device offers transfer only (SCP, no SFTP), so it cannot change permissions";
  });
  await open();
  expect(
    target.querySelector("[data-files-permissions-error]")!.textContent,
  ).toContain("transfer only");
  expect(target.querySelector("[data-files-permissions-grid]")).toBeNull();
  expect(apply().disabled).toBe(true);
});
