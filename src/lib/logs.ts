// Where session logs go and what their files are called (#151): the
// wrappers around the shell's commands. The core decides everything here.

import { invoke } from "@tauri-apps/api/core";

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
  source: "default" | "preference" | "workspace";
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
}

/** An example file name for a template, or why it is not one. */
export interface LogNamePreview {
  example: string | null;
  error: string | null;
}

export function logSettings(): Promise<LogSettings> {
  return invoke<LogSettings>("log_settings");
}

/** Approves the log folder the open workspace suggests, as shown. */
export function approveLogFolder(path: string): Promise<void> {
  return invoke("log_folder_approve", { path });
}

export function previewLogFileName(template: string): Promise<LogNamePreview> {
  return invoke<LogNamePreview>("log_file_name_preview", { template });
}
