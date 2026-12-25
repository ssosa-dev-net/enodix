// The vault: the app's own encrypted credential store behind a master
// password. The password goes to the core for one call and is never kept
// here.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** No vault file (the keychain is used), or one that is locked or open;
 * or the vault was on and its file is gone (#98). */
export type VaultStatus = "off" | "locked" | "unlocked" | "missing";

/** Why a vault action did not work. */
export interface VaultFailure {
  kind:
    | "wrongPassword"
    | "damaged"
    | "invalid"
    | "noKeychain"
    | "missing"
    | "failed";
  message: string;
}

export function vaultStatus() {
  return invoke<VaultStatus>("vault_status");
}

/** Whether the system has a keychain; without one the vault is the only
 * store (Linux). */
export function vaultKeychain() {
  return invoke<boolean>("vault_keychain");
}

export function unlockVault(password: string) {
  return invoke<void>("vault_unlock", { password });
}

/** Whether to ask where logins should be kept, before a password is stored
 * (#509): once, and not somebody who has profiles already. */
export function vaultOffered() {
  return invoke<boolean>("vault_offered");
}

/** The user chose the keychain, and is not asked again. */
export function declineVault() {
  return invoke<void>("vault_decline");
}

/** Moves every workspace's profiles and secrets into a new vault: this
 * copy's, not those `otherLogins` counts. */
export function turnOnVault(password: string, repeated: string) {
  return invoke<VaultStatus>("vault_turn_on", { password, repeated });
}

/** How many logins there are. */
export interface LoginCount {
  profiles: number;
  secrets: number;
}

/** "3 profiles and 1 secret"; only what there is, and "" for none. */
export function loginCount({ profiles, secrets }: LoginCount): string {
  const counted = (count: number, one: string) =>
    count === 0 ? [] : [`${count} ${one}${count === 1 ? "" : "s"}`];
  return [...counted(profiles, "profile"), ...counted(secrets, "secret")].join(
    " and ",
  );
}

/** The logins in the keychain that are not this copy's (#519): the
 * installed app's, seen from a copy with a data folder of its own. */
export function otherLogins() {
  return invoke<LoginCount>("vault_other_logins");
}

/** Moves those into the unlocked vault too. Resolves to how many stay in
 * the keychain, as the vault has another login of the same name. */
export function takeInOtherLogins() {
  return invoke<LoginCount>("vault_take_in_others");
}

/** Changes the master password; `current` must open the vault. */
export function changeVaultPassword(
  current: string,
  password: string,
  repeated: string,
) {
  return invoke<void>("vault_change_password", {
    current,
    password,
    repeated,
  });
}

/** Moves everything back to the keychain and removes the vault file. */
export function turnOffVault(password: string) {
  return invoke<VaultStatus>("vault_turn_off", { password });
}

/** Deletes the locked vault and everything in it (forgotten password). */
export function startVaultOver() {
  return invoke<VaultStatus>("vault_start_over");
}

/** The unlocked vault's file, if it is older than the one last saved on
 * this computer (#98): its counter and the one saved here. */
export interface OlderVaultFile {
  file: number;
  savedHere: number;
}

export function vaultOlderFile() {
  return invoke<OlderVaultFile | null>("vault_older_file");
}

/** Takes the unlocked vault's file as the current one (#98). */
export function acceptVaultFile() {
  return invoke<void>("vault_accept_file");
}

/** A profile or secret that the unlocked vault and the keychain both have,
 * with different values (#520): nobody gets it until the user chose. Never
 * says a secret. */
export interface UndecidedLogin {
  /** What its workspace's logins are kept under. */
  scope: string;
  /** Its workspace's name, if this computer knows it. */
  workspace: string | null;
  name: string;
  kind: "profile" | "secret";
  /** The username each has, for a profile. */
  vaultUsername: string | null;
  keychainUsername: string | null;
  /** In what the two differ, in words. */
  differs: string[];
}

/** Which of the two stays. */
export type KeptLogin = "vault" | "keychain";

export interface LoginChoice {
  scope: string;
  name: string;
  kind: "profile" | "secret";
  keep: KeptLogin;
}

/** What the user is to decide about the vault's logins and the keychain's. */
export interface UndecidedLogins {
  logins: UndecidedLogin[];
  /** Why no login of the vault is used at all: the keychain, which may have
   * newer ones, cannot be read. */
  withheld: string | null;
}

/** With `again` the keychain is read again first, if it could not be. */
export function undecidedLogins(again: boolean) {
  return invoke<UndecidedLogins>("vault_undecided", { again });
}

/** Keeps the logins chosen, in the vault, and deletes the others. Resolves
 * to what is still to be chosen. */
export function keepLogins(choices: LoginChoice[]) {
  return invoke<UndecidedLogins>("vault_keep_logins", { choices });
}

/** Uses the vault's logins although the keychain cannot be read. */
export function useWithoutComparing() {
  return invoke<UndecidedLogins>("vault_use_without_comparing");
}

/** Turns the vault off while its file is missing (#98). */
export function forgetMissingVault() {
  return invoke<VaultStatus>("vault_forget_missing");
}

/** Locks the vault now (#96): its key, what was read from it and the
 * passwords sessions keep for their reconnects are wiped; open sessions
 * stay connected. */
export function lockVault() {
  return invoke<VaultStatus>("vault_lock");
}

/** Calls `handle` with the vault's status each time it is locked or
 * unlocked, turned on or off, in any window (#96) or by another copy of the
 * app (#520). Resolves to what stops it. */
export function onVaultChanged(handle: (status: VaultStatus) => void) {
  return listen<VaultStatus>("vault-changed", (event) => handle(event.payload));
}

/** What of the computer the app watches for "lock when the computer locks
 * or sleeps" (#355), and why not the rest. */
export interface ComputerWatch {
  locking: boolean;
  sleeping: boolean;
  problem: string | null;
}

export function computerWatchStatus() {
  return invoke<ComputerWatch>("computer_watch_status");
}

/** Follows changes of what is watched (a watcher that started late, or
 * stopped). */
export function onComputerWatchChanged(
  handle: (status: ComputerWatch) => void,
) {
  return listen<ComputerWatch>("computer-watch-changed", (event) =>
    handle(event.payload),
  );
}

export function quitApp() {
  return invoke<void>("app_quit");
}

/** The failure an invoke rejected with, whatever shape it came in. */
export function vaultFailure(error: unknown): VaultFailure {
  if (typeof error === "object" && error !== null && "kind" in error)
    return error as VaultFailure;
  return { kind: "failed", message: String(error) };
}
