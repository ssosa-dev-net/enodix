// Where session logs go and what their files are called (#151): the
// wrappers around the shell's commands. The core decides everything here.

import { invoke } from "@tauri-apps/api/core";
import type { WorkspaceRoot } from "./madeFor";

/** A log folder the open workspace suggests. */
export interface LogFolderSuggestion {
  /** The path as the workspace wrote it. */
  path: string;
  /** The user said yes to this very path for this workspace. */
  approved: boolean;
  /** Why it cannot be used; null when it can. */
  problem: string | null;
}

/** Where logs go now, and whose choice that is. */
export interface LogRoot {
  folder: string;
  source: "policy" | "default" | "preference" | "workspace";
  /** Why the user's own folder was not used; null when it was. */
  problem: string | null;
  suggestion: LogFolderSuggestion | null;
}

export interface LogSettings {
  defaultFolder: string;
  root: LogRoot;
  /** The fields a file name may use, with what each is. */
  fields: [string, string][];
  defaultTemplate: string;
  copies: LogCopyStatus;
  /** Why the copies set in the preferences are not made at all; null when
   * they are, or none are set. */
  copiesProblem: string | null;
}

/** Somewhere the logs are copied to, as it goes now (#154). */
export interface LogCopyTarget {
  target: string;
  /** What is not safe about the way the lines go there. */
  warning: string | null;
  /** Why it does not work now; it is tried again until it does. */
  problem: string | null;
  /** The logs that could not be copied, the first with why, while the
   * others are. */
  leftOut: string | null;
  /** Lines never sent, as the server did not answer for too long. */
  lost: number;
}

export interface LogCopyStatus {
  folder: LogCopyTarget | null;
  syslog: LogCopyTarget | null;
}

/** An example file name for a template, or why it is not one. */
export interface LogNamePreview {
  example: string | null;
  error: string | null;
}

/** One thing the check of the logs found (#154). */
export interface LogFinding {
  kind: "record" | "missing" | "changed" | "added" | "unreadable";
  /** The log, below the log folder, or the record's file; of a job run,
   * `jobs/`, the workspace's id, the run's and the file (#495); of a version
   * in the config history, `configs/`, the workspace's id, the host and the
   * version's file (#617). */
  file: string;
  /** What is wrong, in a sentence without its full stop. */
  detail: string;
}

/** What the record says of job runs, compared with those kept here (#495). */
export interface RunCheck {
  /** As they were kept. */
  unchanged: number;
  /** Never ended: still going, or cut short; only the hosts that ended are
   * checked. */
  unfinished: string[];
  /** A file of it could not be written as it ended, so there is no hash of
   * that; the others are as they were kept. */
  notWhole: string[];
  /** Deleted by the app, as the record says: by the user, or by age.
   * `changed`: its description was another one by then. */
  deleted: {
    run: string;
    what: string | null;
    at: string;
    why: "user" | "age";
    changed: boolean;
  }[];
  /** Kept on another computer or in another folder, so not checked. */
  elsewhere: { computer: string | null; folder: string | null; runs: number }[];
  /** Kept here, and not in this record. */
  notRecorded: number;
  /** What else was done or allowed: steps, pastes, scripts, files changed on
   * devices, backups on login, approvals. */
  actions: number;
}

/** What the record says of the versions in the config history, compared with
 * those kept here (#617). */
export interface ConfigCheck {
  /** As they were kept. */
  unchanged: number;
  /** Deleted by the app, as the record says. */
  deleted: { file: string; at: string }[];
  /** Not there; another log folder's record tells of them since. */
  gone: string[];
  /** Kept on another computer or in another folder, so not checked. */
  elsewhere: { computer: string; folder: string; versions: number }[];
  /** Here, and not in this record: from before it told of them, in that of
   * another log folder, or put there by somebody. */
  notRecorded: number;
}

/** The logs, the job runs and the config history, compared with the record
 * beside the logs (#154). */
export interface LogCheck {
  folder: string;
  /** It was checked as a folder logs are copied to. */
  copy: boolean;
  passed: boolean;
  /** The days the record has; 0: there is no record. */
  days: number;
  entries: number;
  unchanged: number;
  findings: LogFinding[];
  /** Never finished: still being written, or the app stopped before. */
  unfinished: string[];
  /** In a copy, the logs that were never finished: they are not there. */
  notCopied: string[];
  /** In a copy, files with a number after the log's name that the app would
   * not have given them. */
  numbered: string[];
  /** Deleted by the app by age, as the record says; `sha256` is null for one
   * that was never finished. */
  deleted: { file: string; at: string; sha256: string | null }[];
  /** There when the record began: it only names them. */
  earlier: string[];
  last: { file: string; at: string | null; hash: string } | null;
  runs: RunCheck;
  configs: ConfigCheck;
}

/** Checks the folder logs go to now, and the job runs and the config history
 * kept here; reads all of them, so it takes a while. */
export function checkLogs(): Promise<LogCheck> {
  return invoke<LogCheck>("logs_check");
}

/** How copying the logs goes now: only what the app knows by itself, no file
 * is read for it. */
export function logCopyStatus(): Promise<LogCopyStatus> {
  return invoke<LogCopyStatus>("log_copy_status");
}

export function logSettings(): Promise<LogSettings> {
  return invoke<LogSettings>("log_settings");
}

/** Approves the log folder the open workspace suggests, as shown. */
export function approveLogFolder(
  workspace: WorkspaceRoot,
  path: string,
): Promise<void> {
  return invoke("log_folder_approve", { workspace, path });
}

export function previewLogFileName(template: string): Promise<LogNamePreview> {
  return invoke<LogNamePreview>("log_file_name_preview", { template });
}
