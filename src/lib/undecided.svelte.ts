// The logins that the vault and the system's keychain both have with
// different values (#520), shown in the card after an unlock and in the
// Preferences' Security section: the same ones in both. Or why it is not known
// whether there are any, as the keychain cannot be read.

import { listen } from "@tauri-apps/api/event";
import {
  keepLogins,
  onVaultChanged,
  undecidedLogins,
  useWithoutComparing,
  vaultFailure,
  type LoginChoice,
  type UndecidedLogin,
  type UndecidedLogins,
} from "./vault";

export const undecided = $state({
  logins: [] as UndecidedLogin[],
  /** Why none of the vault's logins is used, if so. */
  withheld: null as string | null,
  /** What went wrong with the last choice, until the next one. */
  error: null as string | null,
});

// Answers can arrive out of order; only the latest request's counts.
let latest = 0;

async function adopt(request: Promise<UndecidedLogins>) {
  const ticket = ++latest;
  const found = await request;
  if (ticket !== latest) return;
  undecided.logins = found?.logins ?? [];
  undecided.withheld = found?.withheld ?? null;
}

/** Asks which there are now; with `again` the keychain is read again, if it
 * could not be. */
export function refreshUndecided(again = false) {
  return adopt(
    undecidedLogins(again).catch(() => ({ logins: [], withheld: null })),
  );
}

/** Asks which there are now, and again whenever the vault is unlocked,
 * locked or turned off, or some were chosen in any window. Returns what
 * stops it. */
export function followUndecided(): () => void {
  void refreshUndecided();
  const stops = [
    onVaultChanged(() => {
      undecided.error = null;
      void refreshUndecided();
    }),
    listen("profiles-changed", () => void refreshUndecided()),
  ];
  return () => {
    for (const stop of stops) void stop.then((unlisten) => unlisten());
  };
}

/** Keeps the logins chosen and deletes the others. */
export function keepChosen(choices: LoginChoice[]) {
  return decide(keepLogins(choices));
}

/** Uses the vault's logins without knowing what the keychain has. */
export function useTheVaults() {
  return decide(useWithoutComparing());
}

async function decide(decision: Promise<UndecidedLogins>) {
  undecided.error = null;
  try {
    await adopt(decision);
  } catch (failure) {
    undecided.error = vaultFailure(failure).message;
    // Some may be settled all the same.
    await refreshUndecided();
  }
}
