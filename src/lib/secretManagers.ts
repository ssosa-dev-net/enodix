// The team's secret managers (#177): where a profile's secret is when one
// keeps it, which command line client of each runs on this computer, and
// the lookups that run now. A reference says where a secret is and is no
// secret itself; the secret never comes to the interface.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

export type SecretManager = "one_password" | "bitwarden" | "vault" | "pass";

/** The managers as their makers write them. */
export const MANAGERS: { manager: SecretManager; title: string }[] = [
  { manager: "one_password", title: "1Password" },
  { manager: "bitwarden", title: "Bitwarden" },
  { manager: "vault", title: "HashiCorp Vault" },
  { manager: "pass", title: "pass" },
];

/** Where a secret is in a manager. */
export type SecretReference =
  | { manager: "one_password"; reference: string; account?: string | null }
  | { manager: "bitwarden"; item: string; field: string }
  | { manager: "vault"; path: string; field: string }
  | { manager: "pass"; entry: string };

/** The secrets of a profile a manager keeps; null: kept on this computer. */
export interface ManagedSecrets {
  /** The password, or the passphrase of the private key. */
  secret: SecretReference | null;
  enable_secret: SecretReference | null;
}

/** The client of a manager on this computer. */
export interface ManagerProgram {
  manager: SecretManager;
  title: string;
  /** The name it is looked for by, such as `op`. */
  program: string;
  /** The user chose it in the Preferences. */
  chosen: boolean;
  /** The full path that is run; null: none. */
  path: string | null;
  /** Why none is. */
  problem: string | null;
}

/** A lookup that runs, or waits for its manager's turn. */
export interface WaitingLookup {
  id: number;
  manager: SecretManager;
  title: string;
  what: "password" | "passphrase" | "enable_secret";
  profile: string;
  started: boolean;
}

export const managerTitle = (manager: SecretManager) =>
  MANAGERS.find((known) => known.manager === manager)?.title ?? manager;

/** Where `reference` points, on one line. */
export function referenceText(reference: SecretReference): string {
  switch (reference.manager) {
    case "one_password":
      return reference.account
        ? `${reference.reference} (${reference.account})`
        : reference.reference;
    case "bitwarden":
      return `${reference.field} of ${reference.item}`;
    case "vault":
      return `${reference.field} of ${reference.path}`;
    case "pass":
      return reference.entry;
  }
}

/** The form's fields for a reference: every manager's, so that changing
 * the manager and back loses nothing typed. */
export interface PlaceDraft {
  /** Empty: the secret is kept on this computer. */
  manager: SecretManager | "";
  reference: string;
  account: string;
  item: string;
  itemField: string;
  path: string;
  pathField: string;
  entry: string;
}

export function placeDraft(
  stored: SecretReference | null | undefined,
): PlaceDraft {
  const draft: PlaceDraft = {
    manager: stored?.manager ?? "",
    reference: "",
    account: "",
    item: "",
    itemField: "password",
    path: "",
    pathField: "password",
    entry: "",
  };
  switch (stored?.manager) {
    case "one_password":
      draft.reference = stored.reference;
      draft.account = stored.account ?? "";
      break;
    case "bitwarden":
      draft.item = stored.item;
      draft.itemField = stored.field;
      break;
    case "vault":
      draft.path = stored.path;
      draft.pathField = stored.field;
      break;
    case "pass":
      draft.entry = stored.entry;
      break;
  }
  return draft;
}

/** The reference `draft` names; null: kept on this computer. */
export function placeReference(draft: PlaceDraft): SecretReference | null {
  switch (draft.manager) {
    case "":
      return null;
    case "one_password": {
      const account = draft.account.trim();
      return {
        manager: "one_password",
        reference: draft.reference.trim(),
        account: account === "" ? null : account,
      };
    }
    case "bitwarden":
      return {
        manager: "bitwarden",
        item: draft.item.trim(),
        field: draft.itemField.trim(),
      };
    case "vault":
      return {
        manager: "vault",
        path: draft.path.trim(),
        field: draft.pathField.trim(),
      };
    case "pass":
      return { manager: "pass", entry: draft.entry.trim() };
  }
}

/** The client of each manager, as it is now. */
export function secretManagerPrograms() {
  return invoke<ManagerProgram[]>("secret_managers_list");
}

/** Asks the user for a client's program; null if they cancel. */
export async function pickManagerProgram(
  title: string,
): Promise<string | null> {
  const file = await open({
    title: `Choose the command line client of ${title}`,
  });
  return typeof file === "string" ? file : null;
}

export const SECRET_LOOKUPS_EVENT = "secret-lookups-changed";

export function waitingLookups() {
  return invoke<WaitingLookup[]>("secret_lookups_waiting");
}

/** Calls `heard` with the lookups that run, each time they change;
 * resolves to the function that stops listening. */
export function onWaitingLookups(heard: (waiting: WaitingLookup[]) => void) {
  return listen<WaitingLookup[]>(SECRET_LOOKUPS_EVENT, (event) =>
    heard(event.payload),
  );
}

/** Ends the client of the lookup `id`; the logins that wait for it fail. */
export function stopLookup(id: number) {
  return invoke<boolean>("secret_lookup_stop", { id });
}
