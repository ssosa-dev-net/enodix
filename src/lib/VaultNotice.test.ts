// The vault's record (#98) in the window: a vault file gone while the
// vault is on is said in a card that blocks nothing, with "Look again" and
// "Turn the vault off"; a file older than the one last saved here is said
// after the unlock, with "Use this file as it is".

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import VaultNotice from "./VaultNotice.svelte";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function card(): HTMLElement | null {
  return target.querySelector("[data-vault-notice]");
}

function press(name: string) {
  const button = target.querySelector<HTMLButtonElement>(
    `button[data-vault-notice="${name}"]`,
  );
  expect(button, name).not.toBeNull();
  button!.click();
}

test("a missing vault file is said, and turning the vault off ends it", async () => {
  shell.answer("vault_status", () => "missing");
  shell.answer("vault_forget_missing", () => "off");
  shown = mount(VaultNotice, {
    target,
    props: { unlocks: 0, onlocked: () => {} },
  });
  await settle();
  expect(card()?.dataset.vaultNotice).toBe("missing");

  press("turn-off");
  await settle();
  expect(shell.called("vault_forget_missing")).toHaveLength(1);
  expect(card()).toBeNull();
});

test("looking again finds the file back: the vault locks and asks for its password", async () => {
  let status = "missing";
  shell.answer("vault_status", () => status);
  const onlocked = vi.fn();
  shown = mount(VaultNotice, { target, props: { unlocks: 0, onlocked } });
  await settle();

  press("look-again");
  await settle();
  expect(
    target.querySelector("[data-vault-notice-message]")?.textContent,
  ).toContain("still missing");
  expect(onlocked).not.toHaveBeenCalled();

  status = "locked";
  press("look-again");
  await settle();
  expect(onlocked).toHaveBeenCalledOnce();
  expect(card()).toBeNull();
});

test("an older file is said after an unlock, and accepted", async () => {
  shell.answer("vault_status", () => "locked");
  shell.answer("vault_older_file", () => ({ file: 2, savedHere: 3 }));
  const props = reactiveProps({ unlocks: 0, onlocked: () => {} });
  shown = mount(VaultNotice, { target, props });
  await settle();
  expect(card()).toBeNull();
  expect(shell.called("vault_older_file")).toHaveLength(0);

  props.unlocks = 1;
  flushSync();
  await settle();
  expect(card()?.dataset.vaultNotice).toBe("older");

  press("accept");
  await settle();
  expect(shell.called("vault_accept_file")).toHaveLength(1);
  expect(card()).toBeNull();
});

test("a file that is not older says nothing after the unlock", async () => {
  shell.answer("vault_status", () => "unlocked");
  shell.answer("vault_older_file", () => null);
  shown = mount(VaultNotice, {
    target,
    props: { unlocks: 1, onlocked: () => {} },
  });
  await settle();
  expect(shell.called("vault_older_file")).toHaveLength(1);
  expect(card()).toBeNull();
});
