// The vault under the administrator's policy (#176) as the window shows it:
// Preferences, Security with what is held and how far the user may still
// choose, the card that asks for the vault, and the profile that waits for
// it. What the policy does is the core's (`tests/policy_enforcement.rs`).

import { flushSync, mount, unmount, type Component } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import CredentialsView from "./CredentialsView.svelte";
import ProfileForm from "./ProfileForm.svelte";
import { inventory } from "./inventory.svelte";
import {
  policy,
  type Held,
  type PolicyRule,
  type PolicySetting,
  type PolicyView,
} from "./policy.svelte";
import { preferences, type Preferences } from "./preferences.svelte";
import { profiles } from "./profiles.svelte";
import SchedulesPanel from "./SchedulesPanel.svelte";
import VaultNotice from "./VaultNotice.svelte";
import VaultSection from "./VaultSection.svelte";
import { setViewOpener } from "./views";
import type { VaultStatus } from "./vault";
import type { WorkspaceView } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

const NOTE = "Set by your organisation";
const AT_MOST = "Your organisation allows 15 minutes at most";

/** A policy with these rules, as the shell tells of it. */
function under(
  rules: Partial<Record<PolicySetting, PolicyRule>>,
  held: Held[] = [],
): PolicyView {
  return {
    report: {
      set: true,
      file: "/etc/policy.yaml",
      groupPolicy: null,
      settings: Object.entries(rules).map(([setting, rule]) => ({
        setting: setting as PolicySetting,
        title: setting,
        rule,
        explanation: "",
        source: "file",
      })),
      notApplied: [],
      fullyApplied: true,
      notices: [],
      alsoChangeableBy: [],
      readAtMs: 1_797_000_000_000,
    },
    preferences: held,
    settings: [],
  };
}

const REQUIRED = under({ vault: "required" });
const LOCKS = under(
  { vault_lock_minutes: "set", vault_lock_with_computer: "required" },
  [
    {
      field: "vaultLockMinutes",
      setting: "vault_lock_minutes",
      value: 15,
      overrides: false,
      note: AT_MOST,
      atMost: 15,
    },
    {
      field: "vaultLockWithComputer",
      setting: "vault_lock_with_computer",
      value: true,
      overrides: true,
      note: NOTE,
    },
  ],
);

let shell: FakeShell;
let status: VaultStatus;
let mounted: ReturnType<typeof mount>[] = [];

const listed = (needsVault: boolean) => ({
  profiles: [],
  missing: [],
  secrets: [],
  proxy_logins: [],
  needs_vault: needsVault,
  no_keychain: null,
});

beforeEach(() => {
  shell = fakeShell();
  status = "unlocked";
  inventory.workspace = {
    root: "/ws",
    tree: { name: "lab" },
    saved_jobs: [],
    filters: [],
  } as unknown as WorkspaceView;
  shell.answer("vault_status", () => status);
  shell.answer("vault_keychain", () => true);
  shell.answer("vault_other_logins", () => ({ profiles: 0, secrets: 0 }));
  shell.answer("vault_turn_on", () => (status = "unlocked"));
  shell.answer("profiles_list", () => listed(status === "off"));
  shell.answer("credential_agent_decisions", () => []);
  shell.answer("credential_agent_requests", () => []);
  shell.answer(
    "preferences_save",
    (args) => (args as { preferences: Preferences }).preferences,
  );
});

afterEach(async () => {
  for (const component of mounted) await unmount(component);
  mounted = [];
  document.body.innerHTML = "";
  policy.view = null;
  inventory.workspace = null;
  profiles.view = listed(false);
  preferences.current.vaultLockMinutes = 60;
  preferences.current.vaultLockWithComputer = true;
});

async function show<P extends Record<string, unknown>>(
  component: Component<P>,
  props: P,
) {
  mounted.push(mount(component, { target: document.body, props }));
  await settle();
  flushSync();
}

const find = <E extends HTMLElement = HTMLElement>(selector: string) =>
  document.querySelector<E>(selector);
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim() ?? "";
const minutes = () => find<HTMLInputElement>("[name=vault-lock-minutes]")!;

async function type(name: string, value: string) {
  const field = find<HTMLInputElement>(`[name=${name}]`)!;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  field.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  flushSync();
}

const saved = () =>
  shell
    .called("preferences_save")
    .map((call) => (call.args as { preferences: Preferences }).preferences);

// ---- Preferences, Security ----

test("a vault that is required stays on", async () => {
  policy.view = REQUIRED;
  await show(VaultSection, {});
  expect(find("[data-vault=change]")).not.toBeNull();
  expect(find("[data-vault=turn-off]")).toBeNull();
  expect(text("[data-held=vault]")).toContain("so it stays on");

  policy.view = null;
  flushSync();
  expect(find("[data-vault=turn-off]")).not.toBeNull();
  expect(find("[data-held]")).toBeNull();
});

test("a vault that is required and off says what does not work, and can be turned on", async () => {
  policy.view = REQUIRED;
  status = "off";
  await show(VaultSection, {});
  expect(text("[data-held=vault]")).toContain("none can be saved");
  expect(find("[data-vault=turn-on]")).not.toBeNull();
});

test("the user may choose fewer minutes than the policy, not more and not never", async () => {
  policy.view = LOCKS;
  preferences.current.vaultLockMinutes = 60;
  await show(VaultSection, {});
  expect([minutes().value, minutes().min, minutes().max]).toEqual([
    "15",
    "1",
    "15",
  ]);
  expect(text("[data-held=vault_lock_minutes]")).toBe(AT_MOST);
  expect(minutes().getAttribute("aria-describedby")).toBe(
    find("[data-held=vault_lock_minutes]")!.id,
  );
  for (const refused of ["30", "0", "", "2.5"]) {
    await type("vault-lock-minutes", refused);
    expect(minutes().value).toBe("15");
  }
  // The user's own choice is kept for when the policy goes.
  expect(saved()).toEqual([]);

  await type("vault-lock-minutes", "5");
  expect(saved().map((each) => each.vaultLockMinutes)).toEqual([5]);
  expect(minutes().value).toBe("5");
});

test("without a policy the minutes are the user's, 0 for never", async () => {
  preferences.current.vaultLockMinutes = 60;
  await show(VaultSection, {});
  expect([minutes().min, minutes().max]).toEqual(["0", "1440"]);
  await type("vault-lock-minutes", "0");
  await type("vault-lock-minutes", "5000");
  await type("vault-lock-minutes", "9000");
  expect(saved().map((each) => each.vaultLockMinutes)).toEqual([0, 1440, 1440]);
  expect(minutes().value).toBe("1440");
});

test("locking with the computer is locked on, and what is not heard is still said", async () => {
  policy.view = LOCKS;
  preferences.current.vaultLockMinutes = 0;
  preferences.current.vaultLockWithComputer = false;
  shell.answer("computer_watch_status", () => ({
    locking: false,
    sleeping: false,
    problem: "no system bus",
  }));
  await show(VaultSection, {});
  const box = find<HTMLInputElement>("[name=vault-lock-with-computer]")!;
  expect([box.checked, box.disabled]).toEqual([true, true]);
  expect(text("[data-held=vault_lock_with_computer]")).toBe(NOTE);
  expect(text("[data-computer-watch]")).toContain(
    "still locks after 15 minutes",
  );
  expect(preferences.current.vaultLockWithComputer).toBe(false);
});

// ---- The card ----

const card = () => find("[data-vault-notice]")?.dataset.vaultNotice;

test("a card asks for the vault that is required, and goes once it is on", async () => {
  status = "off";
  const opened = vi.fn();
  setViewOpener(opened);
  await show(VaultNotice, { onlocked: () => {} });
  expect(card()).toBeUndefined();

  policy.view = REQUIRED;
  flushSync();
  expect(card()).toBe("required");
  find("button[data-vault-notice=open]")!.click();
  expect(opened).toHaveBeenCalledWith({ view: "preferences", subject: null });
  expect(card()).toBe("required");

  // In whichever window.
  await shell.emit("vault-changed", "unlocked");
  await settle();
  expect(card()).toBeUndefined();
  // A forgotten password: another vault is to begin.
  await shell.emit("vault-changed", "off");
  await settle();
  expect(card()).toBe("required");
  find("button[data-vault-notice=not-now]")!.click();
  flushSync();
  expect(card()).toBeUndefined();
});

test("no card asks for the vault while the policy could not be read yet", async () => {
  status = "off";
  policy.view = {
    ...REQUIRED,
    report: { ...REQUIRED.report, readAtMs: null },
  };
  await show(VaultNotice, { onlocked: () => {} });
  expect(find("[data-vault-notice=required]")).toBeNull();

  policy.view = REQUIRED;
  flushSync();
  expect(find("[data-vault-notice=required]")).not.toBeNull();
});

test("a vault whose file is missing is given up for another one", async () => {
  policy.view = REQUIRED;
  status = "missing";
  shell.answer("vault_forget_missing", () => (status = "off"));
  await show(VaultNotice, { onlocked: () => {} });
  expect(card()).toBe("missing");
  expect(text("[data-vault-notice=missing] .detail")).toContain(
    "on again to begin a new one",
  );
  find("button[data-vault-notice=turn-off]")!.click();
  await settle();
  flushSync();
  expect(card()).toBe("required");
});

// ---- Schedules ----

test("schedules say that the policy leaves them without logins", async () => {
  policy.view = REQUIRED;
  status = "off";
  shell.answer("schedules_list", () => ({
    refused: null,
    vault: true,
    schedules: [],
    checked: null,
  }));
  await show(SchedulesPanel, {});
  expect(text("[data-schedules-vault]")).toContain(
    "Your organisation requires the vault, and nobody is there to unlock it",
  );
});

// ---- Credentials ----

test("the Credentials view says that the keychain's logins are not used", async () => {
  policy.view = REQUIRED;
  status = "off";
  await show(CredentialsView, {});
  expect(text("[data-credentials-vault]")).toContain(
    "not used. Your organisation requires the vault, and it is off.",
  );
  expect(find("[data-profiles-needs-vault]")).not.toBeNull();
});

test("a profile waits for the vault that is required, and is saved into it", async () => {
  policy.view = REQUIRED;
  status = "off";
  profiles.view = listed(true);
  shell.answer("profile_save", () => listed(false));
  const onsaved = vi.fn();
  await show(ProfileForm, {
    workspace: rootAt("/ws"),
    profile: null,
    confirm: "Save",
    onsaved,
    oncancel: () => {},
  });
  await type("profile-name", "lab");
  await type("profile-username", "eng");
  await type("profile-password", "secret");
  find("form")!.dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  await settle();
  flushSync();
  expect(text("[data-needs-vault=explain]")).toContain(
    "Your organisation requires the vault",
  );
  expect(shell.called("profile_save")).toHaveLength(0);

  find("[data-needs-vault-action=turn-on]")!.click();
  await settle();
  flushSync();
  // The keychain's logins move into it, which is said.
  expect(text("[data-vault-warning]")).toContain("move out of the keychain");
  await type("vault-password", "master password");
  await type("vault-repeat", "master password");
  find("[data-vault-form]")!.dispatchEvent(
    new SubmitEvent("submit", { cancelable: true }),
  );
  await settle();
  await settle();
  expect(shell.called("vault_turn_on")).toHaveLength(1);
  expect(shell.called("vault_offered")).toHaveLength(0);
  expect(onsaved).toHaveBeenCalledWith("lab");
});

test("a policy that could not be read yet asks for patience first", async () => {
  status = "off";
  shell.answer("profile_save", () => undefined);
  policy.view = {
    ...REQUIRED,
    report: { ...REQUIRED.report, readAtMs: null },
  };
  profiles.view = listed(true);
  await show(ProfileForm, {
    workspace: rootAt("/ws"),
    profile: null,
    confirm: "Save",
    onsaved: () => {},
    oncancel: () => {},
  });
  await type("profile-name", "lab");
  await type("profile-username", "eng");
  await type("profile-password", "secret");
  find("form")!.dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  await settle();
  flushSync();
  const said = text("[data-needs-vault=explain]");
  expect(said).toContain("could not be read yet, and it may require the vault");
  expect(said).toContain("Try again in a moment, or turn the vault on");
});
