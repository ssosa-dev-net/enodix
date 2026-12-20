// Who ran what (#153): the day's job runs, snippet steps and confirmed
// pastes, and the session logs that could not be closed (#363), as the
// core lists them. The interface only shows them.

import { invoke } from "@tauri-apps/api/core";

export type ActivityKind = "run" | "steps" | "paste" | "script" | "log";

/** Who did something: the operating system account the app ran as, the
 * computer and the app's version. */
export interface Operator {
  user: string;
  computer: string;
  app_version: string;
  /** The system did not say who the user is: the name is what the
   * environment said, which anyone starting the app can set (#363). */
  user_from_environment?: boolean;
}

/** One thing that was done, newest first in a day's list. */
export interface ActivityEntry {
  /** When it started, RFC 3339 in local time. */
  at: string;
  kind: ActivityKind;
  /** None for a run kept before operators were recorded. */
  operator: Operator | null;
  /** "snippet Upgrade, steps 1 to 7", "paste of 12 lines to 3 sessions". */
  what: string;
  /** The names of the hosts or sessions it went to. */
  hosts: string[];
  /** For a run: how it came out ("3 done, 1 failed", "not finished"); for
   * a log that could not be closed: its file. */
  outcome?: string;
  /** For a paste: a keyed digest of its lines. */
  digest?: string;
  workspace?: string;
  run?: string;
}

/** What was done on `day` (`YYYY-MM-DD`; none: today) on this computer. */
export function activityDay(day?: string) {
  return invoke<ActivityEntry[]>("activity_day", { day: day ?? null });
}

export const KIND_NAMES: Record<ActivityKind, string> = {
  run: "Job run",
  steps: "Steps",
  paste: "Paste",
  script: "Script in a session",
  log: "Session log",
};

/** "user@computer", marked when the name came from the environment, or
 * "unknown operator" for an old run. */
export function operatorLabel(operator: Operator | null) {
  if (!operator) return "unknown operator";
  const label = `${operator.user}@${operator.computer}`;
  return operator.user_from_environment
    ? `${label} (user name from the environment)`
    : label;
}
