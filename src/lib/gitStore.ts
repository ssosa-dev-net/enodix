// The git repository around a folder chosen for config backups: the core
// finds it, and keeps the user's yes on this computer (`configs/git.rs`).

import { invoke } from "@tauri-apps/api/core";

export interface OuterRepository {
  /** The folder, links followed. */
  folder: string;
  /** The top folder of the repository it is in. */
  repository: string;
  /** The user allowed commits from the one into the other. */
  approved: boolean;
}

/** The other repository that backups into `folder` would be committed to;
 * null when `folder` is the top of its own. Rejects when it cannot be used
 * at all. */
export function outerRepository(
  folder: string,
): Promise<OuterRepository | null> {
  return invoke<OuterRepository | null>("config_git_outer", { folder });
}

/** Allows those commits, as they were shown. */
export function approveOuterRepository(outer: OuterRepository): Promise<void> {
  return invoke("config_git_outer_approve", {
    folder: outer.folder,
    repository: outer.repository,
  });
}
