// Schedules (#329): a saved job or a config backup that runs by itself,
// registered by the app with the system's scheduler (Task Scheduler on
// Windows, a systemd user timer on Linux). The core keeps them on this
// computer, by workspace id; here they are listed, planned for review, set
// and removed.

import { invoke } from "@tauri-apps/api/core";
import type { JobPlan, JobTarget, StoredRun } from "./jobs";
import { hostSavesDone } from "./hostSaves";
import { preferencesSaved } from "./preferences.svelte";
import type { WorkspaceRoot } from "./madeFor";

export type Day = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";

export const DAYS: { day: Day; name: string }[] = [
  { day: "mon", name: "Mon" },
  { day: "tue", name: "Tue" },
  { day: "wed", name: "Wed" },
  { day: "thu", name: "Thu" },
  { day: "fri", name: "Fri" },
  { day: "sat", name: "Sat" },
  { day: "sun", name: "Sun" },
];

/** When a schedule runs, on the local clock. */
export type ScheduleWhen =
  | { kind: "daily"; at: string }
  | { kind: "weekly"; days: Day[]; at: string }
  | { kind: "everyHours"; hours: number; from: string };

/** What a schedule runs. */
export type ScheduledWork =
  { kind: "backup" } | { kind: "savedJob"; name: string };

/** Which hosts, as `enodix-cli` limits them. */
export type ScheduleLimit =
  | { kind: "all" }
  | { kind: "folder"; value: string }
  | { kind: "filter"; value: string }
  | { kind: "hosts"; value: string[] };

/** When a schedule is next due. */
export interface NextDue {
  /** The moment, RFC 3339; null when the clock skips that time. */
  at: string | null;
  /** `YYYY-MM-DD HH:MM` on the clock. */
  clock: string;
  /** Summer time starts then: the time does not exist that day. */
  skipped?: boolean;
}

export interface Schedule {
  id: string;
  name: string;
  /** The workspace's folder it runs. */
  workspace: WorkspaceRoot;
  work: ScheduledWork;
  limit: ScheduleLimit;
  when: ScheduleWhen;
  /** The digest of the plan reviewed: any other plan is not run. */
  digest: string;
  production: boolean;
  guarded: boolean;
  allowSkipped: boolean;
  /** The day it was set. */
  since: string;
  /** When its plan was reviewed. */
  reviewed: string;
  /** When it runs, in words. */
  whenText: string;
  nextDue: NextDue | null;
  /**
   * The folder it runs, seen from the one open: this one, another copy of
   * the workspace (the same id), or a folder the workspace has left (gone,
   * or holding another workspace now).
   */
  folder: ScheduleFolder;
}

export type ScheduleFolder = "here" | "other" | "left";

export interface ScheduleNote {
  /** The workspace's identifier. */
  workspace: string;
  id: string;
  name: string;
}

/** What the app's start found of the registered tasks. */
export interface ScheduleCheck {
  registeredAgain: ScheduleNote[];
  updated: ScheduleNote[];
  removed: string[];
  workspaceGone: ScheduleNote[];
  failed: { name: string; reason: string }[];
}

export interface SchedulesView {
  /** Why schedules cannot be set here (macOS, a portable copy). */
  refused: string | null;
  /** The logins are in the vault, or the policy requires that: scheduled
   * runs cannot unlock it. */
  vault: boolean;
  schedules: Schedule[];
  checked: ScheduleCheck | null;
}

export interface SchedulePlan {
  target: JobTarget;
  plan: JobPlan;
  digest: string;
  vault: boolean;
}

export interface NewSchedule {
  id?: string | null;
  name: string;
  work: ScheduledWork;
  limit: ScheduleLimit;
  when: ScheduleWhen;
  digest: string;
  production: boolean;
  guarded: boolean;
  allowSkipped: boolean;
}

export function listSchedules() {
  return invoke<SchedulesView>("schedules_list");
}

export function dismissScheduleCheck() {
  return invoke<void>("schedules_check_dismiss");
}

/** Plans `work` as its scheduled run will, for the user to review. */
export async function planSchedule(
  workspace: WorkspaceRoot,
  work: ScheduledWork,
  limit: ScheduleLimit,
  production: boolean,
  guarded: boolean,
) {
  await Promise.all([hostSavesDone(), preferencesSaved()]);
  return invoke<SchedulePlan>("schedule_plan", {
    workspace,
    work,
    limit,
    production,
    guarded,
  });
}

/** Sets `schedule` (refused if its plan is no longer the one shown). */
export async function setSchedule(
  workspace: WorkspaceRoot,
  schedule: NewSchedule,
) {
  await Promise.all([hostSavesDone(), preferencesSaved()]);
  return invoke<Schedule>("schedule_set", { workspace, schedule });
}

export function removeSchedule(workspace: WorkspaceRoot, id: string) {
  return invoke<void>("schedule_remove", { workspace, id });
}

/**
 * Moves the schedule `id` to the folder the workspace is open from now
 * (refused while its own folder still holds the workspace).
 */
export function moveScheduleHere(workspace: WorkspaceRoot, id: string) {
  return invoke<Schedule>("schedule_move_here", { workspace, id });
}

/** What a schedule runs, in words. */
export function workText(work: ScheduledWork): string {
  return work.kind === "backup" ? "Config backup" : work.name;
}

/** Which hosts, in words. */
export function limitText(limit: ScheduleLimit): string {
  switch (limit.kind) {
    case "all":
      return "every host";
    case "folder":
      return limit.value.replace(/^[/\\]+|[/\\]+$/g, "") === ""
        ? "every host"
        : `folder ${limit.value}`;
    case "filter":
      return `filter ${limit.value}`;
    case "hosts":
      return limit.value.length === 1
        ? limit.value[0]
        : `${limit.value.length} hosts`;
  }
}

/** When it is next due, in words. */
export function nextDueText(due: NextDue | null): string {
  if (!due) return "never";
  if (due.skipped)
    return `${due.clock}, a time the clock skips (summer time starts): the system's scheduler decides when it runs`;
  const date = due.at ? new Date(due.at) : null;
  return date && !Number.isNaN(date.getTime())
    ? date.toLocaleString(undefined, {
        weekday: "short",
        year: "numeric",
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      })
    : due.clock;
}

/** How a schedule's last run went, from the kept runs (newest first). */
export interface LastOutcome {
  run: StoredRun;
  /** "leftOut": every host that ran finished, but some did not run. */
  kind: "ok" | "leftOut" | "failed" | "notRun" | "unfinished";
  text: string;
  /** Its plan is no longer the one reviewed: review it again. */
  needsReview: boolean;
}

/**
 * How the last of `runs` that `schedule` started went. Hosts left out are
 * always said; they are no warning for a schedule told to allow them.
 */
export function lastOutcome(
  schedule: Pick<Schedule, "name" | "allowSkipped">,
  runs: StoredRun[],
): LastOutcome | null {
  const run = runs.find((entry) => entry.schedule === schedule.name);
  if (!run) return null;
  if (run.not_run) {
    return {
      run,
      kind: "notRun",
      text: `not run: ${run.not_run}`,
      needsReview: run.not_run.includes("not the one reviewed"),
    };
  }
  if (!run.ended) {
    return {
      run,
      kind: "unfinished",
      text: "running, or interrupted",
      needsReview: false,
    };
  }
  const failed = run.hosts.filter(
    (host) => host.state.kind === "failed" || host.state.kind === "cancelled",
  ).length;
  // Held, as a host refused the password in this run or the last (#488).
  const notTried = run.hosts.filter(
    (host) => host.state.kind === "notTried",
  ).length;
  const done = run.hosts.length - failed - notTried;
  const leftOut = run.skipped.length;
  const gitFailed = run.git_store?.kind === "failed";
  const text = [
    `${done} done`,
    ...(failed ? [`${failed} failed`] : []),
    ...(notTried ? [`${notTried} not tried`] : []),
    ...(leftOut ? [`${leftOut} left out`] : []),
    ...(gitFailed ? ["the git store failed"] : []),
  ].join(", ");
  const kind =
    failed + notTried > 0 || gitFailed
      ? "failed"
      : leftOut > 0 && !schedule.allowSkipped
        ? "leftOut"
        : "ok";
  return { run, kind, text, needsReview: false };
}

/** What the start's check found, line by line. */
export function checkLines(check: ScheduleCheck): string[] {
  const names = (notes: ScheduleNote[]) =>
    notes.map((note) => note.name).join(", ");
  const lines: string[] = [];
  if (check.registeredAgain.length)
    lines.push(
      `Registered again (their task was gone): ${names(check.registeredAgain)}.`,
    );
  if (check.updated.length)
    lines.push(
      `Registered again as they are now (their task differed): ${names(check.updated)}.`,
    );
  if (check.removed.length)
    lines.push(
      `Removed ${check.removed.length} task${check.removed.length === 1 ? "" : "s"} no schedule has any more.`,
    );
  if (check.workspaceGone.length)
    lines.push(
      `The workspace folder can't be found for: ${names(check.workspaceGone)}. Their runs fail until it is back; if the workspace moved, open it from its new place and run them there, or remove them.`,
    );
  for (const failure of check.failed)
    lines.push(`${failure.name ? `${failure.name}: ` : ""}${failure.reason}`);
  return lines;
}

/** The names of the hosts a plan left out for `kind` (a skip reason). */
export function leftOut(plan: JobPlan, kind: string): string[] {
  return plan.skipped
    .filter((host) => host.reason.kind === kind)
    .map((host) => host.name);
}
