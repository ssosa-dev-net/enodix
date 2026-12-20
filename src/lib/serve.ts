// What the temporary servers' panels share (#137): the addresses offered,
// how an open session's device is reached (#352), the time left, sizes and
// why a server ended. The TFTP (`tftp.svelte.ts`) and SFTP
// (`sftp.svelte.ts`) stores build on it.

/** An address a server can listen on. */
export interface OfferedAddress {
  address: string;
  interface: string;
  facesADevice: boolean;
}

/** How this computer reaches an open session's device (#352): only a
 * device reached straight is answered by itself, at the address its
 * connection is connected to. */
export type DeviceReach =
  | { kind: "direct"; address: string }
  | { kind: "jumpHost" }
  | { kind: "proxy" }
  | { kind: "systemClient" }
  | { kind: "notConnected" };

/** An open session's device. */
export interface SessionDevice {
  host: string;
  reach: DeviceReach;
}

/** Why a session's device is not answered by itself, in words. */
export function notAnsweredText(reach: DeviceReach): string | null {
  switch (reach.kind) {
    case "direct":
      return null;
    case "jumpHost":
      return "through a jump host";
    case "proxy":
      return "through a proxy";
    case "systemClient":
      return "through the system's ssh client";
    case "notConnected":
      return "not connected";
  }
}

/** The addresses typed into `text` (separated by commas or blanks). */
export function typedAddresses(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((address) => address.trim())
    .filter((address) => address.length > 0);
}

/** The start form's port and time limit, checked; or why not. */
export function checkStart(
  folder: string,
  port: string,
  minutes: string,
  maxMinutes: number,
): { port: number; minutes: number } | { error: string } {
  const chosenPort = Number(port);
  const chosenMinutes = Number(minutes);
  if (!folder.trim()) return { error: "Choose the folder to serve." };
  if (!Number.isInteger(chosenPort) || chosenPort < 1 || chosenPort > 65535)
    return { error: "The port is a number from 1 to 65535." };
  if (
    !Number.isInteger(chosenMinutes) ||
    chosenMinutes < 1 ||
    chosenMinutes > maxMinutes
  )
    return { error: `The time limit is from 1 to ${maxMinutes} minutes.` };
  return { port: chosenPort, minutes: chosenMinutes };
}

/** What is left of its time, in words: `28 min`, `under a minute`. */
export function timeLeft(status: { stopsAt: number }, now: number): string {
  const seconds = Math.max(0, Math.round((status.stopsAt - now) / 1000));
  if (seconds < 60) return "under a minute";
  return `${Math.ceil(seconds / 60)} min`;
}

/** A size in words: `512 B`, `1.4 KB`, `64 MB`. */
export function bytesText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

/** What every server's log line has. */
export interface ServerLogLine {
  id: number;
  /** Milliseconds since 1970. */
  at: number;
  /** `address:port`. */
  peer: string;
  /** The path asked for, or the user name of a login. */
  file: string;
  outcome: { state: string };
}

/** Why a server stopped. */
export type ServerEnd = "timeUp" | "stopped" | "failed" | "slept";

/** Why a server ended, in words. */
export const ENDED_TEXT: Record<ServerEnd, string> = {
  timeUp: "Stopped: its time limit was reached",
  stopped: "Stopped",
  failed: "Stopped: its port failed",
  slept: "Stopped: the computer slept, or its clock jumped",
};
