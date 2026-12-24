// Turning the vault on in a copy of the app whose keychain also holds logins
// of the installed one (#519): they are left there unless the user asks for
// them, and what became of them is said.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import VaultSection from "./VaultSection.svelte";
import { loginCount, type LoginCount } from "./vault";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  vi.restoreAllMocks();
});

/** The Security section with the form open; the keychain holds `others` that
 * are not this copy's. */
async function form(others: () => LoginCount, keychain = true) {
  shell.answer("vault_status", () => "off");
  shell.answer("vault_keychain", () => keychain);
  shell.answer("app_name", () => "Product");
  shell.answer("vault_turn_on", () => "unlocked");
  shell.answer("vault_other_logins", others);
  shown = mount(VaultSection, { target });
  await settle();
  flushSync();
  target.querySelector<HTMLButtonElement>("[data-vault=turn-on]")!.click();
  await settle();
  flushSync();
}

const question = () => target.querySelector("[data-vault-others]");
const choice = (value: string) =>
  target.querySelector<HTMLInputElement>(
    `[name=vault-others][value=${value}]`,
  )!;
const said = () =>
  target
    .querySelector("[data-vault-done]")
    ?.textContent?.replace(/\s+/g, " ")
    .trim();

async function turnOn() {
  for (const name of ["vault-password", "vault-repeat"]) {
    const input = target.querySelector<HTMLInputElement>(`[name=${name}]`)!;
    input.value = "master";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }
  flushSync();
  target.querySelector<HTMLButtonElement>("[data-vault=confirm]")!.click();
  await settle();
  flushSync();
  expect(shell.called("vault_turn_on")).toHaveLength(1);
  expect(target.querySelector("[data-vault-status=unlocked]")).not.toBeNull();
}

test("the logins of other copies are left in the keychain unless asked for", async () => {
  await form(() => ({ profiles: 3, secrets: 1 }));
  const text = question()!.textContent!.replace(/\s+/g, " ");
  expect(text).toContain("The keychain also holds 3 profiles and 1 secret");
  expect(text).toContain("the installed Product");
  expect(choice("leave").checked).toBe(true);
  expect(choice("move").checked).toBe(false);

  await turnOn();
  expect(shell.called("vault_take_in_others")).toEqual([]);
  expect(said()).toBeUndefined();
});

test("they move into the vault when asked for, once it is on", async () => {
  await form(() => ({ profiles: 3, secrets: 1 }));
  shell.answer("vault_take_in_others", () => ({ profiles: 0, secrets: 0 }));
  choice("move").click();
  flushSync();
  await turnOn();
  const commands = shell.calls.map((call) => call.command);
  expect(commands.indexOf("vault_take_in_others")).toBeGreaterThan(
    commands.indexOf("vault_turn_on"),
  );
  expect(said()).toBe(
    "The vault is on, and holds the other logins of the keychain too.",
  );
});

test("choosing to leave them after all moves none", async () => {
  await form(() => ({ profiles: 1, secrets: 0 }));
  choice("move").click();
  flushSync();
  choice("leave").click();
  flushSync();
  await turnOn();
  expect(shell.called("vault_take_in_others")).toEqual([]);
});

test("those that stay, as the vault has others of the same name, are counted", async () => {
  await form(() => ({ profiles: 3, secrets: 0 }));
  shell.answer("vault_take_in_others", () => ({ profiles: 2, secrets: 0 }));
  choice("move").click();
  flushSync();
  await turnOn();
  expect(said()).toContain("but for 2 profiles");
  expect(said()).toContain("still in the keychain");
});

test("a move that fails is said, and the vault is on", async () => {
  await form(() => ({ profiles: 3, secrets: 0 }));
  shell.answer("vault_take_in_others", () => {
    throw { kind: "failed", message: "the keychain refused" };
  });
  choice("move").click();
  flushSync();
  await turnOn();
  expect(said()).toBe(
    "The vault is on, but moving the other logins went wrong: the keychain refused. To try again, turn the vault off and on.",
  );
});

const warning = () =>
  target
    .querySelector("[data-vault-warning]")!
    .textContent!.replace(/\s+/g, " ");

test("nothing is asked where the keychain holds no others, cannot tell, or is not there", async () => {
  await form(() => ({ profiles: 0, secrets: 0 }));
  expect(question()).toBeNull();
  expect(warning()).toContain("Every workspace's profiles and secrets move");
  await turnOn();
  unmount(shown!);

  shell = fakeShell();
  await form(() => {
    throw "the keyring is locked";
  });
  expect(question()).toBeNull();
  expect(warning()).toContain("This copy's profiles and secrets");
  await turnOn();
  unmount(shown!);

  shell = fakeShell();
  await form(() => ({ profiles: 3, secrets: 0 }), false);
  expect(question()).toBeNull();
  expect(shell.called("vault_other_logins")).toEqual([]);
});

test("logins are counted in words", () => {
  expect(loginCount({ profiles: 0, secrets: 0 })).toBe("");
  expect(loginCount({ profiles: 1, secrets: 0 })).toBe("1 profile");
  expect(loginCount({ profiles: 0, secrets: 2 })).toBe("2 secrets");
  expect(loginCount({ profiles: 2, secrets: 1 })).toBe(
    "2 profiles and 1 secret",
  );
});
