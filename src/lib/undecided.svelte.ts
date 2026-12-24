// The logins that the vault and the system's keychain both have with
// different values (#520), shown in the card after an unlock and in the
// Preferences' Security section: the same ones in both.

import { listen } from "@tauri-apps/api/event";
import {
  keepLogins,
  onVaultChanged,
  undecidedLogins,
  vaultFailure,
  type LoginChoice,
  type UndecidedLogin,
} from "./vault";

export const undecided = $state({
  logins: [] as UndecidedLogin[],
  /** What went wrong with the last choice, until the next one. */
  error: null as string | null,
});

// Answers can arrive out of order; only the latest request's counts.
let latest = 0;

async function adopt(request: Promise<UndecidedLogin[]>) {
  const ticket = ++latest;
  const found = await request;
  if (ticket === latest)
    undecided.logins = Array.isArray(found) ? [...found] : [];
}

function refresh() {
  return adopt(undecidedLogins().catch(() => []));
}

/** Asks which there are now, and again whenever the vault is unlocked,
 * locked or turned off, or some were chosen in any window. Returns what
 * stops it. */
export function followUndecided(): () => void {
  void refresh();
  const stops = [
    onVaultChanged(() => {
      undecided.error = null;
      void refresh();
    }),
    listen("profiles-changed", () => void refresh()),
  ];
  return () => {
    for (const stop of stops) void stop.then((unlisten) => unlisten());
  };
}

/** Keeps the logins chosen and deletes the others. */
export async function keepChosen(choices: LoginChoice[]) {
  undecided.error = null;
  try {
    await adopt(keepLogins(choices));
  } catch (failure) {
    undecided.error = vaultFailure(failure).message;
    // Some may be settled all the same.
    await refresh();
  }
}
