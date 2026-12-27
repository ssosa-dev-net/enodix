// A kept layout's session tabs (#104, #233), in the main window and in the
// session windows: what a tab is kept as, and what a restored one, still
// closed, shows and connects to.

import { addressBesides } from "./hostConnect";
import { hostRole, hostSafety, inventory } from "./inventory.svelte";
import type { SavedTab } from "./layout";
import type { WorkspaceRoot } from "./madeFor";
import { NO_SAFETY } from "./paste";
import type { ConnectTarget } from "./session";
import {
  findHost,
  type HostMove,
  type PasteSafety,
  type Role,
} from "./workspace";

/** What a tab was, as a layout keeps it; null for one it cannot keep. */
export function savedOf(target: ConnectTarget, name: string): SavedTab | null {
  switch (target.kind) {
    case "host":
      return { kind: "host", host: target.id, protocol: "own", name };
    case "telnet":
      return { kind: "host", host: target.id, protocol: "telnet", name };
    case "raw":
      return { kind: "host", host: target.id, protocol: "raw", name };
    case "serial":
      return { kind: "host", host: target.id, protocol: "serial", name };
    case "local":
      return { kind: "local", shell: target.shell };
    default:
      // A quick connection holds a typed password and names no host.
      return null;
  }
}

/** What a restored tab connects to once the user says so, and what it
 * shows until then, from the workspace shown. */
export interface ClosedTarget {
  target: ConnectTarget;
  name: string;
  title: string;
  address: string | null;
  /** Its host's id, and the workspace that is in; null: a local shell. */
  host: string | null;
  workspace: WorkspaceRoot | null;
  safety: PasteSafety;
  role: Role | null;
}

/** What `saved` connects to, in the workspace whose layout it is of (by its
 * root); null for a tab that holds no session. */
export function closedTarget(
  saved: SavedTab,
  workspace: WorkspaceRoot,
): ClosedTarget | null {
  if (saved.kind === "host") {
    const id = saved.host;
    const shown =
      inventory.workspace?.root === workspace ? inventory.workspace : null;
    const host = shown ? findHost(shown.tree, id) : null;
    const title = host ? host.name : saved.name;
    return {
      target:
        saved.protocol === "own"
          ? { kind: "host", workspace, id, credentials: null }
          : { kind: saved.protocol, workspace, id },
      name: saved.name,
      title,
      address: host ? addressBesides(host, title) : null,
      host: id,
      workspace,
      safety: (shown && hostSafety(id)) || NO_SAFETY,
      role: shown ? hostRole(id) : null,
    };
  }
  if (saved.kind === "local")
    return {
      target: { kind: "local", shell: saved.shell },
      name: "Local shell",
      title: "Local shell",
      address: null,
      host: null,
      workspace: null,
      safety: NO_SAFETY,
      role: null,
    };
  return null;
}

/** The file name of the host `id` without its extension: the name of a host
 * without one of its own. */
export const fileStem = (id: string) =>
  id.slice(id.lastIndexOf("/") + 1).replace(/\.[^.]*$/, "");

/** `saved` once the hosts of `moves` were renamed or moved, as the core has
 * it from then on; null if it is about none of them. */
export function movedTab(saved: SavedTab, moves: HostMove[]): SavedTab | null {
  if (saved.kind !== "host") return null;
  const move = moves.find((each) => each.from === saved.host);
  if (!move) return null;
  const name =
    saved.name === fileStem(move.from) ? fileStem(move.to) : saved.name;
  return { ...saved, host: move.to, name };
}
