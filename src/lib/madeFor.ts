// Which workspace something was made for (#518). Two workspaces can hold
// the same `core-sw1.yaml`, for another device, so what names a host, a
// profile or a secret says the root of the workspace it was made for
// (`workspaceHere`), and the core refuses it while another one is open.
// Here are the words for what the interface refuses itself, before it asks
// the core.

declare const isRoot: unique symbol;

/**
 * The root of a workspace, by which it is told apart. A type of its own, so
 * that a host's id or a name is never passed in its place: `WorkspaceView`,
 * a session's record and `workspaceHere` have it.
 */
export type WorkspaceRoot = string & { readonly [isRoot]: true };

/** The root while no workspace is open: the core refuses it. */
export const NO_WORKSPACE = "" as WorkspaceRoot;

/** The folder's own name, as a workspace is called on screen. */
function workspaceName(root: string): string {
  const name = root
    .replace(/[\\/]+$/, "")
    .split(/[\\/]/)
    .pop();
  return name || root;
}

/** Two workspaces, given by their roots, as they are called on screen: by
 * their folders' names, or by their paths when those are the same but for
 * their case. */
export function tellApart(
  one: WorkspaceRoot,
  other: WorkspaceRoot,
): [string, string] {
  const names: [string, string] = [workspaceName(one), workspaceName(other)];
  return names[0].toLowerCase() === names[1].toLowerCase()
    ? [one, other]
    : names;
}

/**
 * Why `what`, made for the workspace at `workspace`, does nothing while the
 * one at `open` is open (null: none is), and which one to open. `where` says
 * in which window, when it is not the one the words are shown in.
 */
export function belongsElsewhere(
  what: string,
  workspace: WorkspaceRoot,
  open: WorkspaceRoot | null,
  where = "",
): string {
  const [wanted, now] =
    open === null
      ? [workspaceName(workspace), "no workspace"]
      : tellApart(workspace, open);
  return (
    `${what} belongs to the workspace ${wanted}, but ${now} is open now. ` +
    `Open ${wanted}${where} first.`
  );
}
