// The ways into a host besides its own protocol, as the details sheet and
// the tree's context menu offer them: which protocols, and why one cannot
// be used (the core refuses those anyway; this only says so beforehand).

import type { ConnectTarget, Transport } from "./session";
import type { EffectiveSettings, Origin, Protocol } from "./workspace";

export const PROTOCOL_NAMES: Record<Protocol, string> = {
  ssh: "SSH",
  telnet: "Telnet",
  raw: "Raw TCP",
  serial: "Serial",
};

/** What the header calls each kind of session. */
export const TRANSPORT_NAMES: Record<Transport, string> = {
  ...PROTOCOL_NAMES,
  local: "Local",
};

export interface WayIn {
  protocol: Protocol;
  /** Why it cannot be used, or null. */
  blocked: string | null;
}

const NO_PORT = "Choose the serial port in the serial line settings first";
const NO_RAW_PORT =
  "A raw TCP connection has no default port: set the host's port first";

/**
 * Whether a tab opened with `target` goes through the host's jump host, so
 * that its header names it: SSH, telnet and raw do, and the system ssh tab
 * since #129 (the app connects the jump hosts and tunnels the client);
 * serial and a local shell never do.
 */
export function throughJumpHost(target: ConnectTarget): boolean {
  return (
    target.kind === "host" ||
    target.kind === "telnet" ||
    target.kind === "raw" ||
    target.kind === "systemSsh"
  );
}

/**
 * The jump host `effective` reaches the host `id` through (SSH and telnet
 * both go through it). A host that inherits itself as its jump host
 * connects directly.
 */
export function jumpHostOf(
  id: string,
  effective: EffectiveSettings | null,
): string | null {
  const jump = effective?.jump_host?.value;
  return jump && jump.toLowerCase() !== id.toLowerCase() ? jump : null;
}

/**
 * What of the way to a host over the network is set but cannot be read
 * (#620), as "jump host" or "proxy", with where it is set; null when
 * nothing is. The core connects to no such host. `id` is the host's: one
 * that inherits itself as its jump host is reached directly.
 */
export function unreadableWay(
  id: string,
  effective: EffectiveSettings | null,
): { what: string; origin: Origin } | null {
  if (effective?.unusable_jump_host)
    return { what: "jump host", origin: effective.unusable_jump_host };
  // Behind a jump host, the first one's own proxy counts.
  if (effective?.unusable_proxy && jumpHostOf(id, effective) === null)
    return { what: "proxy", origin: effective.unusable_proxy };
  return null;
}

/** Why SSH, telnet and raw TCP cannot be used, or null. */
function networkBlocked(
  id: string,
  effective: EffectiveSettings | null,
): string | null {
  const unreadable = unreadableWay(id, effective);
  if (!unreadable) return null;
  const { what, origin } = unreadable;
  const file =
    origin.kind === "folder" && origin.path !== ""
      ? `${origin.path}/_folder.yaml`
      : "_folder.yaml";
  return `Its ${what} cannot be read from ${file}: put that file right first`;
}

/** Why the host's own way in cannot be used (serial or raw without a port,
 * or a jump host or proxy that cannot be read). */
export function ownWayBlocked(
  id: string,
  effective: EffectiveSettings | null,
): string | null {
  if (effective && effective.protocol.value !== "serial") {
    const blocked = networkBlocked(id, effective);
    if (blocked) return blocked;
  }
  if (effective?.protocol.value === "raw" && !effective.port) {
    return NO_RAW_PORT;
  }
  return effective?.protocol.value === "serial" &&
    effective.serial.port === null
    ? NO_PORT
    : null;
}

/** The other ways in that are set up (all three while `effective` is not
 * known yet): the console port only where the host has one. */
export function otherWays(
  id: string,
  effective: EffectiveSettings | null,
): WayIn[] {
  const noSerialPort = effective !== null && effective.serial.port === null;
  const network = networkBlocked(id, effective);
  return (["ssh", "telnet", "serial"] as const)
    .filter(
      (protocol) =>
        protocol !== effective?.protocol.value &&
        !(protocol === "serial" && noSerialPort),
    )
    .map((protocol) => ({
      protocol,
      blocked: protocol === "serial" ? null : network,
    }));
}
