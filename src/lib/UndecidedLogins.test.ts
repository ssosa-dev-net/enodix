// The logins that the vault and the keychain both have with different
// values (#520): the user is told which and in what they differ, nothing is
// chosen beforehand, and only what was chosen is sent.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import VaultSection from "./VaultSection.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { UndecidedLogin } from "./vault";

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

const core: UndecidedLogin = {
  scope: "a",
  workspace: "branch-offices",
  name: "core-admin",
  kind: "profile",
  vaultUsername: "noc",
  keychainUsername: "admin",
  differs: ["username", "password"],
};
const token: UndecidedLogin = {
  scope: "b",
  workspace: null,
  name: "netbox-token",
  kind: "secret",
  vaultUsername: null,
  keychainUsername: null,
  differs: ["value"],
};

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("vault_status", () => "unlocked");
  shell.answer("vault_keychain", () => true);
  shell.answer("vault_undecided", () => [core, token]);
  target = document.createElement("div");
  document.body.append(target);
  shown = mount(VaultSection, { target });
  await settle();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function row(name: string): HTMLElement | null {
  return target.querySelector(`[data-undecided-login="${name}"]`);
}

function radio(name: string, keep: string) {
  return row(name)!.querySelector<HTMLInputElement>(`input[value="${keep}"]`)!;
}

function button(name: string) {
  return target.querySelector<HTMLButtonElement>(
    `button[data-undecided="${name}"]`,
  )!;
}

function press(what: HTMLElement) {
  what.click();
  flushSync();
}

test("each login is named with its workspace and in what the two differ", () => {
  const text = (name: string) =>
    row(name)!.textContent!.replace(/\s+/g, " ").trim();
  expect(text("core-admin")).toContain(
    "profile of branch-offices, differs in username, password",
  );
  expect(text("core-admin")).toContain("The vault's, user noc");
  expect(text("core-admin")).toContain("The keychain's, user admin");
  expect(text("netbox-token")).toContain(
    "secret of a workspace not known here, differs in value",
  );
  expect(target.querySelectorAll("input[type=radio]:checked")).toHaveLength(0);
  expect(button("keep").disabled).toBe(true);
});

test("only the logins chosen are sent, and the rest is still asked", async () => {
  shell.answer("vault_keep_logins", () => [token]);
  press(radio("core-admin", "keychain"));
  press(button("keep"));
  await settle();
  expect(shell.called("vault_keep_logins")[0]?.args).toEqual({
    choices: [
      { scope: "a", name: "core-admin", kind: "profile", keep: "keychain" },
    ],
  });
  expect(row("core-admin")).toBeNull();
  expect(row("netbox-token")).not.toBeNull();
  expect(button("keep").disabled).toBe(true);
});

test("all can be chosen at once, and one of them otherwise", async () => {
  shell.answer("vault_keep_logins", () => []);
  press(button("all-vault"));
  press(radio("netbox-token", "keychain"));
  press(button("keep"));
  await settle();
  expect(shell.called("vault_keep_logins")[0]?.args).toEqual({
    choices: [
      { scope: "a", name: "core-admin", kind: "profile", keep: "vault" },
      { scope: "b", name: "netbox-token", kind: "secret", keep: "keychain" },
    ],
  });
  expect(target.querySelector("[data-undecided-logins]")).toBeNull();
});

test("a choice that could not be carried out is said, with what is left", async () => {
  shell.answer("vault_keep_logins", () => {
    throw { kind: "failed", message: "the keychain refused" };
  });
  shell.answer("vault_undecided", () => [token]);
  press(button("all-keychain"));
  press(button("keep"));
  await settle();
  expect(target.querySelector("[data-undecided-error]")?.textContent).toBe(
    "the keychain refused",
  );
  expect(row("core-admin")).toBeNull();
  expect(row("netbox-token")).not.toBeNull();
});

test("none are shown once the vault is locked", async () => {
  shell.answer("vault_undecided", () => []);
  await shell.emit("vault-changed", "locked");
  await settle();
  expect(target.querySelector("[data-undecided-logins]")).toBeNull();
});
