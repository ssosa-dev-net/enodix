// The agent profile's Key select (#122): the agent's keys are listed once
// each, a key stored by its comment shows as the entry that has it, and
// "only this key" cannot outlive the key.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ProfileForm from "./ProfileForm.svelte";
import type { AgentKey, ProfileSummary } from "./credentials";
import { overWindow } from "./overWindow";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

const KEY_A = "SHA256:aaaa";
const KEY_B = "SHA256:bbbb";
const KEYS: AgentKey[] = [
  {
    fingerprint: KEY_A,
    algorithm: "ssh-ed25519",
    comment: "work",
    certificate: false,
  },
  {
    fingerprint: KEY_A,
    algorithm: "ssh-ed25519-cert-v01@openssh.com",
    comment: "work-cert",
    certificate: true,
  },
  {
    fingerprint: KEY_B,
    algorithm: "ssh-ed25519",
    comment: "lab",
    certificate: false,
  },
];

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  shell.answer("agent_keys", () => KEYS);
  shell.answer("profile_save", () => ({
    profiles: [],
    missing: [],
    secrets: [],
    proxy_logins: [],
    needs_vault: false,
    no_keychain: null,
  }));
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

const stored = (key: string | null, only: boolean): ProfileSummary => ({
  name: "lab",
  username: "eng",
  auth: { kind: "agent", key, only_this_key: only },
  has_enable_secret: false,
});

async function open(profile: ProfileSummary) {
  shown = mount(ProfileForm, {
    target,
    props: {
      workspace: rootAt("/ws"),
      profile,
      confirm: "Save",
      onsaved: () => {},
      oncancel: () => {},
    },
  });
  await settle();
}

const select = () =>
  target.querySelector<HTMLSelectElement>("[data-agent-key]")!;
const only = () =>
  target.querySelector<HTMLInputElement>("[name=profile-agent-only]")!;

async function save() {
  target
    .querySelector<HTMLFormElement>("form")!
    .dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  await settle();
  return shell.called("profile_save").at(-1)!.args.draft as {
    auth: { key: string | null; only_this_key: boolean };
  };
}

test("a key and its certificate are one option", async () => {
  await open(stored(null, false));
  const values = [...select().options].map((option) => option.value);
  expect(values).toEqual(["", KEY_A, KEY_B]);
  expect(select().options[1].textContent).toContain(
    "used with its certificate",
  );
});

test("a key stored by its comment is selected by its fingerprint", async () => {
  await open(stored("lab", true));
  expect(select().value).toBe(KEY_B);
  expect(only().checked).toBe(true);
  const draft = await save();
  expect(draft.auth).toMatchObject({ key: KEY_B, only_this_key: true });
});

test("clearing the key forces only this key off", async () => {
  await open(stored(KEY_A, true));
  expect(only().disabled).toBe(false);

  select().value = "";
  select().dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  expect(only().disabled).toBe(true);

  const draft = await save();
  expect(draft.auth).toEqual({
    kind: "agent",
    key: null,
    only_this_key: false,
  });
});

// --- Secrets the team's secret manager keeps (#177) ---

const field = <T extends HTMLElement = HTMLInputElement>(name: string) =>
  target.querySelector<T>(`[name=${name}]`);

async function pick(name: string, value: string) {
  const element = field<HTMLSelectElement>(name)!;
  element.value = value;
  element.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
}

async function type(name: string, value: string) {
  const element = field(name)!;
  element.value = value;
  element.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
}

const saved = () => shell.called("profile_save").at(-1)!.args;

test("a password can be kept in a secret manager, by reference", async () => {
  shell.answer("secret_managers_list", () => [
    {
      manager: "one_password",
      title: "1Password",
      program: "op",
      chosen: false,
      path: "C:\\Tools\\op.exe",
      problem: null,
    },
    {
      manager: "vault",
      title: "HashiCorp Vault",
      program: "vault",
      chosen: false,
      path: null,
      problem: "it was not found on the PATH",
    },
  ]);
  await open({
    name: "lab",
    username: "eng",
    auth: { kind: "password" },
    has_enable_secret: false,
  });
  // Typed before the choice, and not sent with it.
  await type("profile-password", "typed");
  await pick("profile-secret-manager", "one_password");
  expect(field("profile-password")).toBeNull();
  expect(
    target
      .querySelector("[data-secret-client=found]")!
      .textContent!.replace(/\s+/g, " ")
      .trim(),
  ).toBe("Read when a login needs it by C:\\Tools\\op.exe, and kept nowhere.");
  await type("profile-secret-reference", " op://lab/core/password ");
  await pick("profile-enable-secret-manager", "vault");
  expect(
    target.querySelector("[data-secret-client=problem]")!.textContent,
  ).toContain("not found on the PATH");
  await type("profile-enable-secret-path", "secret/network/core");
  await type("profile-enable-secret-field", "enable");
  await save();
  expect(saved()).toEqual({
    workspace: "/ws",
    previous: "lab",
    draft: {
      name: "lab",
      username: "eng",
      auth: { kind: "password", password: null },
      enable_secret: null,
    },
    managed: {
      secret: {
        manager: "one_password",
        reference: "op://lab/core/password",
        account: null,
      },
      enable_secret: {
        manager: "vault",
        path: "secret/network/core",
        field: "enable",
      },
    },
  });
});

test("a reference is shown to be changed, and going back asks for the password", async () => {
  await open({
    name: "lab",
    username: "eng",
    auth: { kind: "password" },
    has_enable_secret: true,
    managed: {
      secret: { manager: "bitwarden", item: "core", field: "password" },
      enable_secret: { manager: "pass", entry: "network/enable" },
    },
  });
  expect(field("profile-secret-item")!.value).toBe("core");
  expect(field("profile-enable-secret-entry")!.value).toBe("network/enable");

  await pick("profile-secret-manager", "");
  await pick("profile-enable-secret-manager", "");
  // Nothing is stored here to keep.
  expect(field("profile-password")!.required).toBe(true);
  expect(field("profile-password")!.placeholder).toBe("");
  expect(field("profile-enable")!.placeholder).toBe("");
  await type("profile-password", "typed");
  await save();
  expect(saved().draft).toMatchObject({
    auth: { kind: "password", password: "typed" },
    enable_secret: null,
  });
  expect(saved().managed).toEqual({ secret: null, enable_secret: null });
});

test("a key's passphrase can be kept there, and an agent has none", async () => {
  await open({
    name: "lab",
    username: "eng",
    auth: { kind: "private_key", key_file: "C:\\k", has_passphrase: true },
    has_enable_secret: false,
  });
  await pick("profile-secret-manager", "pass");
  await type("profile-secret-entry", "keys/lab");
  await save();
  expect(saved()).toMatchObject({
    draft: {
      auth: { kind: "private_key", key_file: "C:\\k", passphrase: null },
    },
    managed: { secret: { manager: "pass", entry: "keys/lab" } },
  });

  await pick("profile-auth", "agent");
  expect(field("profile-secret-manager")).toBeNull();
  await save();
  expect(saved().managed).toEqual({ secret: null, enable_secret: null });
});

// --- Where logins are kept, asked before the first password (#509) ---

const LAB: ProfileSummary = {
  name: "lab",
  username: "eng",
  auth: { kind: "password" },
  has_enable_secret: false,
};

const offer = () =>
  target.querySelector<HTMLElement>("[data-vault-offer]")?.dataset.vaultOffer;

async function submit() {
  target
    .querySelector<HTMLFormElement>("form")!
    .dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  await settle();
}

async function answerOffer(action: string) {
  target
    .querySelector<HTMLButtonElement>(`[data-vault-offer-action=${action}]`)!
    .click();
  await settle();
}

const password = () => (saved().draft as { auth: unknown }).auth;

test("the first password waits for where to keep it: in the keychain", async () => {
  shell.answer("vault_offered", () => true);
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  expect(offer()).toBe("ask");
  expect(shell.called("profile_save")).toHaveLength(0);
  // The Enter that saved must not choose an answer.
  expect(document.activeElement?.tagName).toBe("P");

  await answerOffer("keychain");
  expect(shell.called("vault_decline")).toHaveLength(1);
  expect(shell.called("vault_turn_on")).toHaveLength(0);
  expect(shell.called("profile_save")).toHaveLength(1);
  expect(password()).toEqual({ kind: "password", password: "typed" });
});

test("the first password waits for where to keep it: in the vault", async () => {
  shell.answer("vault_offered", () => true);
  shell.answer("vault_turn_on", () => "unlocked");
  shell.answer("vault_other_logins", () => ({ profiles: 0, secrets: 0 }));
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  await answerOffer("vault");
  await type("vault-password", "master password");
  await type("vault-repeat", "master password");
  expect(shell.called("profile_save")).toHaveLength(0);
  await submit();

  const order = shell.calls
    .map((call) => call.command)
    .filter((name) => ["vault_turn_on", "profile_save"].includes(name));
  expect(order).toEqual(["vault_turn_on", "profile_save"]);
  expect(shell.called("vault_decline")).toHaveLength(0);
  expect(password()).toEqual({ kind: "password", password: "typed" });
});

test("what became of the keychain's other logins is read before the save", async () => {
  shell.answer("vault_offered", () => true);
  shell.answer("vault_turn_on", () => "unlocked");
  shell.answer("vault_other_logins", () => ({ profiles: 2, secrets: 0 }));
  shell.answer("vault_take_in_others", () => {
    throw { kind: "failed", message: "it is locked" };
  });
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  await answerOffer("vault");
  target
    .querySelector<HTMLInputElement>("[name=vault-others][value=move]")!
    .click();
  await type("vault-password", "master password");
  await type("vault-repeat", "master password");
  await submit();
  expect(offer()).toBe("note");
  expect(target.textContent).toContain("it is locked");
  expect(shell.called("profile_save")).toHaveLength(0);
  await answerOffer("save");
  expect(password()).toEqual({ kind: "password", password: "typed" });
});

test("going back from the question keeps what was typed and chooses nothing", async () => {
  shell.answer("vault_offered", () => true);
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  await answerOffer("vault");
  target.querySelector<HTMLButtonElement>("[data-vault=cancel]")!.click();
  await settle();
  expect(offer()).toBe("ask");
  target
    .querySelector("[data-vault-offer]")!
    .dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  await settle();
  expect(offer()).toBeUndefined();
  expect(field("profile-password")!.value).toBe("typed");
  expect(shell.called("vault_decline")).toHaveLength(0);
  expect(shell.called("profile_save")).toHaveLength(0);
});

test("a profile that stores no secret here asks nothing", async () => {
  shell.answer("vault_offered", () => true);
  await open(stored(null, false));
  await submit();
  expect(shell.called("vault_offered")).toHaveLength(0);
  expect(shell.called("profile_save")).toHaveLength(1);

  // An enable secret is one, whatever the login.
  await type("profile-enable", "en4ble");
  await submit();
  expect(offer()).toBe("ask");
});

test("a passphrase is asked about too, and somebody who chose is not", async () => {
  shell.answer("vault_offered", () => false);
  await open({
    name: "lab",
    username: "eng",
    auth: { kind: "private_key", key_file: "C:\\k", has_passphrase: false },
    has_enable_secret: false,
  });
  await type("profile-passphrase", "typed");
  await submit();
  expect(shell.called("vault_offered")).toHaveLength(1);
  expect(offer()).toBeUndefined();
  expect(shell.called("profile_save")).toHaveLength(1);
});

test("turning the vault on cannot be cancelled half way", async () => {
  const turning = pending<string>();
  shell.answer("vault_offered", () => true);
  shell.answer("vault_turn_on", () => turning.promise);
  shell.answer("vault_other_logins", () => ({ profiles: 0, secrets: 0 }));
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  await answerOffer("vault");
  await type("vault-password", "master password");
  await type("vault-repeat", "master password");
  await submit();
  const cancel = target.querySelector<HTMLButtonElement>(
    "[data-vault=cancel]",
  )!;
  expect(cancel.disabled).toBe(true);
  target
    .querySelector("[data-vault-form]")!
    .dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  await settle();
  expect(offer()).toBe("turn-on");

  // Failed: said there, and the question can be answered again.
  turning.reject({ kind: "failed", message: "no room on the disk" });
  await settle();
  expect(target.textContent).toContain("no room on the disk");
  expect(shell.called("profile_save")).toHaveLength(0);
  target.querySelector<HTMLButtonElement>("[data-vault=cancel]")!.click();
  await settle();
  await answerOffer("keychain");
  expect(password()).toEqual({ kind: "password", password: "typed" });
});

test("a vault turned on elsewhere meanwhile is said, not taken for the keychain", async () => {
  shell.answer("vault_offered", () => true);
  shell.answer("vault_status", () => "unlocked");
  await open(LAB);
  await type("profile-password", "typed");
  await submit();
  await answerOffer("keychain");
  expect(offer()).toBe("note");
  expect(target.textContent).toContain("The vault was turned on meanwhile");
  expect(shell.called("profile_save")).toHaveLength(0);
  await answerOffer("save");
  expect(shell.called("profile_save")).toHaveLength(1);
});

test("it takes the keyboard from nothing, but not under a dialog", async () => {
  const props = {
    workspace: rootAt("/ws"),
    profile: null,
    fixedName: "lab",
    confirm: "Save",
    onsaved() {},
    oncancel() {},
  };
  const dialog = document.body.appendChild(document.createElement("div"));
  const open = overWindow(dialog, () => {}) as { destroy(): void };
  shown = mount(ProfileForm, { target, props });
  await settle();
  expect(document.activeElement).toBe(document.body);
  await unmount(shown);
  open.destroy();
  dialog.remove();

  shown = mount(ProfileForm, { target, props });
  await settle();
  expect(document.activeElement).toBe(
    target.querySelector("[name=profile-username]"),
  );
});
