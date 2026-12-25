// The open workspace's credential profiles and the names of its secrets,
// as the interface shows them, and the vault's state, for the Credentials
// side view. Fetched again whenever the workspace changes, since the
// profiles it names may change with it, and after every vault change.

import { listen } from "@tauri-apps/api/event";
import * as api from "./credentials";
import type { ProfileDraft, ProfilesView } from "./credentials";
import type { ManagedSecrets } from "./secretManagers";
import { onVaultChanged, vaultStatus, type VaultStatus } from "./vault";
import type { WorkspaceRoot } from "./madeFor";

const NONE: ProfilesView = {
  profiles: [],
  missing: [],
  secrets: [],
  proxy_logins: [],
  needs_vault: false,
  no_keychain: null,
};

export const profiles = $state({
  view: { ...NONE },
  /** Why the profiles could not be read, if they could not. */
  error: null as string | null,
  /** Whether the vault is off, locked or unlocked; null until known. */
  vault: null as VaultStatus | null,
});

// Answers can arrive out of order; only the latest request's counts.
let latest = 0;

/** Shows the profiles `request` returns; resolves to its error, if any. */
async function adopt(request: Promise<ProfilesView>): Promise<string | null> {
  const ticket = ++latest;
  try {
    const view = await request;
    if (ticket === latest) {
      profiles.view = view;
      profiles.error = null;
    }
    return null;
  } catch (error) {
    return String(error);
  }
}

/** Shows none until they are asked for again: another workspace opened,
 * whose `admin` is another login (#518). */
export function forgetProfiles() {
  latest += 1;
  profiles.view = { ...NONE };
  profiles.error = null;
}

export async function refreshProfiles() {
  const [error] = await Promise.all([
    adopt(api.listProfiles()),
    refreshVault(),
  ]);
  profiles.error = error;
}

let following: Promise<unknown> | null = null;

/** Asks for the profiles again whenever the core changed one on its own,
 * as a session saving a key's passphrase in it (#121), the vault was
 * locked or unlocked (#96), or the policy changed; once per window. */
export function followProfiles(): Promise<unknown> {
  following ??= Promise.all([
    listen("profiles-changed", () => void refreshProfiles()),
    onVaultChanged(() => void refreshProfiles()),
    // It may require the vault (#176).
    listen("policy-changed", () => void refreshProfiles()),
  ]);
  return following;
}

/** Asks the core whether the vault is off, locked or unlocked. */
async function refreshVault() {
  try {
    profiles.vault = await vaultStatus();
  } catch {
    profiles.vault = null;
  }
}

// What follows is for the workspace at `workspace`, the one the form or the
// list was opened in, and refused while another is open.

/** Resolves to an error to show, or null once saved. */
export function saveProfile(
  workspace: WorkspaceRoot,
  previous: string | null,
  draft: ProfileDraft,
  managed: ManagedSecrets,
) {
  return adopt(api.saveProfile(workspace, previous, draft, managed));
}

/** Resolves to an error to show, or null once deleted. */
export function deleteProfile(workspace: WorkspaceRoot, name: string) {
  return adopt(api.deleteProfile(workspace, name));
}

/** Resolves to an error to show, or null once saved. */
export function saveSecret(
  workspace: WorkspaceRoot,
  name: string,
  value: string,
  replace: boolean,
  proxyLogin = false,
) {
  return adopt(api.saveSecret(workspace, name, value, replace, proxyLogin));
}

/** Resolves to an error to show, or null once marked or unmarked. */
export function markProxyLogin(
  workspace: WorkspaceRoot,
  name: string,
  proxyLogin: boolean,
) {
  return adopt(api.markProxyLogin(workspace, name, proxyLogin));
}

/** Resolves to an error to show, or null once deleted. */
export function deleteSecret(workspace: WorkspaceRoot, name: string) {
  return adopt(api.deleteSecret(workspace, name));
}

/** Every profile name worth offering: the stored ones and the missing. */
export function profileNames(): string[] {
  return [
    ...profiles.view.profiles.map((profile) => profile.name),
    ...profiles.view.missing,
  ];
}
