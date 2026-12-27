// Where the host list says which environment a row belongs to. A line at the
// list's left edge says it on every row (`.env-line` in app.css: solid for
// production, dashed for staging, dotted for lab); the word is written where
// the line starts, and wherever that place may be out of sight.

import type { TreeRow } from "./treeRows";
import type { Environment, Folder } from "./workspace";

/** What a folder holds, its folders' hosts included. */
export interface FolderEnvironment {
  /** The environment of all its hosts; null: they differ, one has none, or
   * there is no host. */
  all: Environment | null;
  /** Whether any of its hosts is in production. */
  production: boolean;
}

/** What every folder of `tree` holds, by path. */
export function folderEnvironments(
  tree: Folder,
  environmentOf: (id: string) => Environment | null,
): Map<string, FolderEnvironment> {
  const found = new Map<string, FolderEnvironment>();
  /** The environments below `folder`, null for a host without one. */
  const walk = (folder: Folder): Set<Environment | null> => {
    const seen = new Set<Environment | null>();
    for (const host of folder.hosts) seen.add(environmentOf(host.id));
    for (const child of folder.folders) {
      for (const environment of walk(child)) seen.add(environment);
    }
    found.set(folder.path, {
      all: seen.size === 1 ? [...seen][0] : null,
      production: seen.has("production"),
    });
    return seen;
  };
  walk(tree);
  return found;
}

/** What a row of the host list says of its environment. */
export interface RowEnvironment {
  /** The line at the row's left edge; null: none. */
  line: Environment | null;
  /** Whether the row writes the word, not only its accessible name. */
  word: boolean;
  /** A closed folder with some production hosts among others. */
  someProduction: boolean;
}

/**
 * What `row` says. The word is on the topmost folder whose hosts are all of
 * one environment, on a host outside such a folder, and on `always` rows:
 * those of a filtered list, the selected one and the first one in sight.
 */
export function rowEnvironment(
  row: TreeRow,
  parent: string,
  folders: Map<string, FolderEnvironment>,
  environmentOf: (id: string) => Environment | null,
  always: boolean,
): RowEnvironment {
  const own = row.kind === "folder" ? folders.get(row.folder.path) : undefined;
  const line =
    row.kind === "folder" ? (own?.all ?? null) : environmentOf(row.host.id);
  // The workspace's own folder has no row to write the word on.
  const said = parent !== "" && !!folders.get(parent)?.all;
  return {
    line,
    word: line !== null && (always || !said),
    someProduction:
      row.kind === "folder" &&
      !row.open &&
      line === null &&
      (own?.production ?? false),
  };
}
