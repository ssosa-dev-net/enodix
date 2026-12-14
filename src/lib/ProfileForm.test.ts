// The agent profile's Key select (#122): the agent's keys are listed once
// each, a key stored by its comment shows as the entry that has it, and
// "only this key" cannot outlive the key.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ProfileForm from "./ProfileForm.svelte";
import type { AgentKey, ProfileSummary } from "./credentials";
import { fakeShell, settle, type FakeShell } from "../test/shell";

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
