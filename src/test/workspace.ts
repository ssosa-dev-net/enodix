// An open workspace for the interface's tests, as the core shows one.

import type { WorkspaceRoot } from "../lib/madeFor";
import type { Host, WorkspaceView } from "../lib/workspace";

/** The folder at `path` as a workspace's root. */
export const rootAt = (path: string) => path as WorkspaceRoot;

/** A workspace of `hosts` alone, whose folder is `root`. */
export function workspaceView(
  root = "/ws",
  hosts: Partial<Host>[] = [],
  revision = 1,
): WorkspaceView {
  return {
    revision,
    root,
    tree: {
      name: root.split("/").pop(),
      path: "",
      folders: [],
      hosts: hosts.map((host) => ({ name: host.id, settings: {}, ...host })),
    },
    roles: [],
    host_roles: {},
    reconnecting_hosts: [],
    host_safety: {},
    filters: [],
    highlight_rules: [],
    platforms: [],
    platform_names: {},
    snippets: [],
    saved_jobs: [],
    problems: [],
    unavailable: null,
  } as unknown as WorkspaceView;
}
