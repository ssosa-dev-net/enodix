// The hosts connected to last, for the palette to open on (#705). Kept by
// the page, on this computer only and for each workspace apart; a host that
// is gone from the workspace since is not listed.

/** The most kept for a workspace. */
const KEPT = 12;

const place = (workspace: string) => `recent-hosts ${workspace}`;

/** The hosts connected to last in the workspace at `workspace`, by id, the
 * newest first. */
export function recentHosts(workspace: string | null): string[] {
  if (workspace === null) return [];
  try {
    const kept: unknown = JSON.parse(
      localStorage.getItem(place(workspace)) ?? "[]",
    );
    return Array.isArray(kept)
      ? kept.filter((id): id is string => typeof id === "string")
      : [];
  } catch {
    // Nothing readable, or no storage: none.
    return [];
  }
}

/** Notes that `host` was connected to. */
export function connectedTo(workspace: string | null, host: string) {
  if (workspace === null) return;
  const kept = [
    host,
    ...recentHosts(workspace).filter((id) => id !== host),
  ].slice(0, KEPT);
  try {
    localStorage.setItem(place(workspace), JSON.stringify(kept));
  } catch {
    // The palette opens without them.
  }
}
