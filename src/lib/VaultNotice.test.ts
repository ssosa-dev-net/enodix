// The vault's record (#98) in the window: a vault file gone while the
// vault is on is said in a card that blocks nothing, with "Look again" and
// "Turn the vault off"; a file older than the one last saved here is said
// after the unlock, with "Use this file as it is"; and so are the logins
// that the vault and the keychain have with different values (#520).

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import VaultNotice from "./VaultNotice.svelte";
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
    props: { onlocked: () => {} },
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
  shown = mount(VaultNotice, { target, props: { onlocked } });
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

test("an older file is said after each unlock, and accepted", async () => {
  shell.answer("vault_status", () => "locked");
  shell.answer("vault_older_file", () => ({ file: 2, savedHere: 3 }));
  shown = mount(VaultNotice, { target, props: { onlocked: () => {} } });
  await settle();
  expect(card()).toBeNull();
  expect(shell.called("vault_older_file")).toHaveLength(0);

  await shell.emit("vault-changed", "unlocked");
  await settle();
  expect(card()?.dataset.vaultNotice).toBe("older");
  press("dismiss");
  await settle();
  expect(card()).toBeNull();

  await shell.emit("vault-changed", "locked");
  await shell.emit("vault-changed", "unlocked");
  await settle();
  press("accept");
  await settle();
  expect(shell.called("vault_accept_file")).toHaveLength(1);
  expect(card()).toBeNull();
});

test("a file that is not older says nothing after the unlock", async () => {
  shell.answer("vault_status", () => "unlocked");
  shell.answer("vault_older_file", () => null);
  shown = mount(VaultNotice, { target, props: { onlocked: () => {} } });
  await settle();
  expect(shell.called("vault_older_file")).toHaveLength(1);
  expect(card()).toBeNull();
});

test("logins to choose are asked for after an unlock, and can wait until the next", async () => {
  shell.answer("vault_status", () => "locked");
  shell.answer("vault_undecided", () => ({ logins: [], withheld: null }));
  shown = mount(VaultNotice, { target, props: { onlocked: () => {} } });
  await settle();
  expect(card()).toBeNull();

  const login = {
    scope: "a",
    workspace: "branch-offices",
    name: "core-admin",
    kind: "profile",
    vaultUsername: "noc",
    keychainUsername: "noc",
    differs: ["password"],
  };
  shell.answer("vault_undecided", () => ({ logins: [login], withheld: null }));
  await shell.emit("vault-changed", "unlocked");
  await settle();
  expect(card()?.dataset.vaultNotice).toBe("undecided");
  expect(target.querySelector("[data-undecided-login]")).not.toBeNull();
  target
    .querySelector<HTMLButtonElement>('button[data-undecided="later"]')!
    .click();
  await settle();
  expect(card()).toBeNull();

  await shell.emit("vault-changed", "locked");
  await shell.emit("vault-changed", "unlocked");
  await settle();
  expect(card()?.dataset.vaultNotice).toBe("undecided");
  // Chosen elsewhere, in the Preferences say.
  shell.answer("vault_undecided", () => ({ logins: [], withheld: null }));
  await shell.emit("profiles-changed", null);
  await settle();
  expect(card()).toBeNull();
});

test("a choice that could not be carried out in full is said until closed", async () => {
  shell.answer("vault_status", () => "unlocked");
  let logins = [
    {
      scope: "a",
      workspace: "branch-offices",
      name: "core-admin",
      kind: "profile",
      vaultUsername: "noc",
      keychainUsername: "noc",
      differs: ["password"],
    },
  ];
  shell.answer("vault_undecided", () => ({ logins: logins, withheld: null }));
  shell.answer("vault_keep_logins", () => {
    logins = [];
    throw { kind: "failed", message: "some are still in the keychain" };
  });
  shown = mount(VaultNotice, { target, props: { onlocked: () => {} } });
  await settle();
  target.querySelector<HTMLInputElement>("input[value=vault]")!.click();
  await settle();
  target
    .querySelector<HTMLButtonElement>('button[data-undecided="keep"]')!
    .click();
  await settle();
  expect(card()?.textContent).toContain("some are still in the keychain");
  expect(card()?.textContent).toContain("Your choice could not be finished");
  press("close");
  await settle();
  expect(card()).toBeNull();
});
