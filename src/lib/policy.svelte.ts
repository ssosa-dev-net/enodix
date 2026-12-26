// The administrator's policy (#176), as the core reads and enforces it
// (`enodix_core::policy`). The interface only shows it: which controls it
// decides (locked, with what holds and a note), what is wrong with it, and
// the "Set by your organisation" part of Preferences. Nothing here can
// change it, and what it decides is never saved as the user's own choice.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Settings } from "./workspace";

export type PolicySetting =
  | "legacy_crypto"
  | "update_check"
  | "session_logs"
  | "log_folder"
  | "log_syslog"
  | "vault"
  | "vault_lock_minutes"
  | "vault_lock_with_computer"
  | "agent_forwarding"
  | "x11_forwarding"
  | "full_x11_forwarding"
  | "port_forwards"
  | "script_tunnels"
  | "temporary_servers"
  | "shared_jump_logins"
  | "shared_jump_login_minutes"
  | "script_jobs"
  | "proxy_commands"
  | "workspace_folders";
/** Where a rule comes from: Windows' Group Policy, or the policy file. */
export type PolicySource = "group_policy" | "file";
/** `set`: a value counts, which stands beside it. */
export type PolicyRule = "forbidden" | "required" | "set";

/** One of the user's or a workspace's settings that the policy decides. */
export interface Held {
  /** The field of `Preferences` or `Settings`. */
  field: string;
  setting: PolicySetting;
  /** What holds: on or off, a text or a number. */
  value: boolean | string | number;
  /** The user or the workspace chose something else. */
  overrides: boolean;
  /** Shown beside the control. */
  note: string;
  /** The control is not locked: the user may choose a number from 1 to this. */
  atMost?: number;
}

export interface PolicyReport {
  /** There is a policy; without one the rest is empty. */
  set: boolean;
  /** The policy file, if there is one. */
  file: string | null;
  /** The registry key, if Group Policy wrote settings there. */
  groupPolicy: string | null;
  settings: {
    setting: PolicySetting;
    title: string;
    rule: PolicyRule;
    /** What it is set to; only with the rule `set`. */
    value?: string;
    /** The same for a setting that takes a list. */
    values?: string[];
    explanation: string;
    source: PolicySource;
  }[];
  /** What stands in it and does not count as written. */
  notApplied: {
    kind: "unknownKey" | "wrongValue" | "notYaml";
    source: PolicySource;
    key: string | null;
    line: number | null;
    what: string;
  }[];
  fullyApplied: boolean;
  /** What everybody is told for as long as it is so, in whole sentences. */
  notices: string[];
  /** Other accounts that can change it, which is normal. */
  alsoChangeableBy: string[];
  /** When it was last read, in milliseconds since 1970 (a failed
   * attempt does not count). */
  readAtMs: number | null;
}

export interface PolicyView {
  report: PolicyReport;
  preferences: Held[];
  settings: Held[];
}

/** The policy as this window last heard; null until the shell answers. */
export const policy = $state<{ view: PolicyView | null }>({ view: null });

let latest = 0;

/** Asks for the policy again (its time of reading, too). */
export async function refreshPolicy() {
  const mine = ++latest;
  try {
    const view = (await invoke<PolicyView | null>("policy_get")) ?? null;
    if (mine === latest) policy.view = view;
  } catch {
    // Kept as it was: the core enforces it whatever is shown.
  }
}

/** Follows the policy in this window, as long as it is there. */
export async function followPolicy() {
  // Listening first: a change while the answer is on its way is not missed.
  await listen("policy-changed", () => void refreshPolicy()).catch(() => {});
  await refreshPolicy();
}

/** The preference `field`, if the policy decides it. */
export function heldPreference(field: string): Held | null {
  return policy.view?.preferences.find((held) => held.field === field) ?? null;
}

/** The setting `field` of hosts and folders, if the policy decides it. */
export function heldSetting(field: string): Held | null {
  return policy.view?.settings.find((held) => held.field === field) ?? null;
}

/** Whether what `held` decides is on; `chosen` where nothing is decided. */
export function heldOr(held: Held | null, chosen: boolean): boolean {
  return held ? held.value === true : chosen;
}

/** The text the policy puts in the preference `field`, whatever the user
 * chose; null if it decides none. */
export function heldText(field: string): string | null {
  const value = heldPreference(field)?.value;
  return typeof value === "string" ? value : null;
}

/** The number that holds for the preference `field` where the user chose
 * `chosen` (0 for never): theirs, unless the policy allows fewer. */
export function heldNumber(field: string, chosen: number): number {
  const most = heldPreference(field)?.atMost;
  return most !== undefined && (chosen < 1 || chosen > most) ? most : chosen;
}

/** Whether the policy requires the vault: while it is off, no saved login is
 * used and none is saved. Not so while the policy could not be read yet: the
 * core then goes by it all the same, but nobody is asked to turn it on for a
 * rule that may not be there. */
export function vaultRequired(): boolean {
  return (
    policyRule("vault") === "required" && policy.view?.report.readAtMs !== null
  );
}

/** Why saved logins are used from the vault only, as a sentence begins;
 * null where the policy does not say so. */
export function onlyTheVault(): string | null {
  if (vaultRequired()) return "Your organisation requires the vault";
  return policyRule("vault") === "required"
    ? "The policy of this computer could not be read yet, and it may require the vault"
    : null;
}

/** What the policy decides of a host or folder to which `settings` apply
 * (those it might decide), with the note that fits them. */
export function heldSettingsOf(
  settings: Partial<Settings>,
): Promise<Held[] | null> {
  return invoke<Held[] | null>("policy_held_settings", { settings });
}

/** What the policy says of `setting`; null leaves it to the user. */
export function policyRule(setting: PolicySetting): PolicyRule | null {
  return (
    policy.view?.report.settings.find((each) => each.setting === setting)
      ?.rule ?? null
  );
}

/** The only folders workspaces may be opened from (and those below them);
 * null where the policy names none. */
export function workspaceFolders(): string[] | null {
  return (
    policy.view?.report.settings.find(
      (each) => each.setting === "workspace_folders",
    )?.values ?? null
  );
}
