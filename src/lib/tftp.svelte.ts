// The temporary TFTP server (#137): started by hand from the TFTP panel,
// for one folder, on one address, for a limited time. The core runs it and
// keeps its log; this keeps every window's view of it, asked again
// whenever the shell says it changed (`tftp-changed`).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** How a request ended, or that it goes on. */
export type TftpOutcome =
  | { state: "inProgress"; bytes: number }
  | { state: "sent"; bytes: number }
  | { state: "received"; bytes: number; savedAs: string }
  | { state: "refused"; reason: string }
  | { state: "failed"; reason: string; bytes: number };

/** A line of the server's log: one request. */
export interface TftpLogEntry {
  id: number;
  /** Milliseconds since 1970. */
  at: number;
  /** `address:port`. */
  peer: string;
  operation: "read" | "write" | "other";
  file: string;
  outcome: TftpOutcome;
}

/** The server as the core reports it. */
export interface TftpStatus {
  /** `address:port` (IPv6 in brackets). */
  address: string;
  folder: string;
  allowWrite: boolean;
  maxUpload: number;
  maxTotalUpload: number;
  maxUploadFiles: number;
  /** What the uploads kept or going on add up to. */
  uploadedBytes: number;
  uploadedFiles: number;
  /** Partial uploads found at start, left by an earlier run: listed,
   * never deleted. */
  partialsLeft: string[];
  /** The addresses answered; null: any. */
  peers: string[] | null;
  peersFollowSessions: boolean;
  startedAt: number;
  stopsAt: number;
  /** null while it listens. */
  ended: null | "timeUp" | "stopped" | "failed" | "slept";
  transfers: number;
  dropped: number;
  /** Requests from addresses not allowed (none answered). */
  notAllowed: number;
  log: TftpLogEntry[];
}

/** An address the server can listen on. */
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

/** What the start form offers. */
export interface TftpOffer {
  addresses: OfferedAddress[];
  suggested: string | null;
  devices: SessionDevice[];
  port: number;
  minutes: number;
  maxMinutes: number;
  maxUpload: number;
  maxTotalUpload: number;
  maxUploadFiles: number;
}

/** What the start form sends. */
export interface TftpStart {
  folder: string;
  address: string;
  port: number;
  minutes: number;
  allowWrite: boolean;
  anyAddress: boolean;
  /** Addresses answered beside the open sessions' devices. */
  also: string[];
}

/** The server, running or the last one stopped; null: none yet. */
export const tftp = $state<{ status: TftpStatus | null }>({ status: null });

let started: Promise<void> | null = null;

async function reload() {
  try {
    tftp.status = await invoke<TftpStatus | null>("tftp_status");
  } catch {
    // Kept as it was: the next change asks again.
  }
}

/** Follows the server; once per window. */
export function followTftp(): Promise<void> {
  started ??= (async () => {
    await listen("tftp-changed", () => void reload());
    await reload();
  })();
  return started;
}

/** Asks for the server's state again (the panel, as it opens). */
export function refreshTftp(): Promise<void> {
  return reload();
}

/** Whether `status` is of a server that listens now. */
export function listening(status: TftpStatus | null): status is TftpStatus {
  return status !== null && status.ended === null;
}

export function tftpOffer(): Promise<TftpOffer> {
  return invoke<TftpOffer>("tftp_offer");
}

export async function startTftp(start: TftpStart): Promise<TftpStatus> {
  const status = await invoke<TftpStatus>("tftp_start", { ...start });
  tftp.status = status;
  return status;
}

export async function stopTftp(): Promise<void> {
  const status = await invoke<TftpStatus | null>("tftp_stop");
  if (status) tftp.status = status;
}

/** What is left of its time, in words: `28 min`, `under a minute`. */
export function timeLeft(status: TftpStatus, now: number): string {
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

/** A log line's result in words. */
export function outcomeText(outcome: TftpOutcome): string {
  switch (outcome.state) {
    case "inProgress":
      return `In progress, ${bytesText(outcome.bytes)}`;
    case "sent":
      return `Sent, ${bytesText(outcome.bytes)}`;
    case "received":
      return `Received, ${bytesText(outcome.bytes)}, saved as ${outcome.savedAs}`;
    case "refused":
      return `Refused: ${outcome.reason}`;
    case "failed":
      return `Failed after ${bytesText(outcome.bytes)}: ${outcome.reason}`;
  }
}

/** Why a server ended, in words. */
export const ENDED_TEXT: Record<NonNullable<TftpStatus["ended"]>, string> = {
  timeUp: "Stopped: its time limit was reached",
  stopped: "Stopped",
  failed: "Stopped: its port failed",
  slept: "Stopped: the computer slept, or its clock jumped",
};
