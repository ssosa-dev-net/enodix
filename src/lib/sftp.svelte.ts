// The temporary SFTP server (#137): started by hand from the SFTP panel,
// for one folder, on one address, for a limited time, with a login made
// for that start. The core runs it and keeps its log; this keeps every
// window's view of it, asked again whenever the shell says it changed
// (`sftp-changed`).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  bytesText,
  type OfferedAddress,
  type ServerEnd,
  type SessionDevice,
} from "./serve";

/** How a line of the log ended, or that it goes on. */
export type SftpOutcome =
  | { state: "inProgress"; bytes: number }
  | { state: "loggedIn" }
  | { state: "sent"; bytes: number }
  | { state: "received"; bytes: number; savedAs: string }
  | { state: "listed"; entries: number; cut: boolean }
  | { state: "refused"; reason: string }
  | { state: "failed"; reason: string; bytes: number };

export type SftpOperation =
  "connect" | "login" | "fetch" | "upload" | "list" | "other";

/** A line of the server's log. */
export interface SftpLogEntry {
  id: number;
  /** Milliseconds since 1970. */
  at: number;
  /** `address:port`. */
  peer: string;
  operation: SftpOperation;
  /** The path, or the user name of a login. */
  file: string;
  outcome: SftpOutcome;
}

/** A host key of the server, as a device shows it. */
export interface SftpHostKey {
  algorithm: string;
  /** `SHA256:...`. */
  fingerprint: string;
}

/** The server as the core reports it. */
export interface SftpStatus {
  /** `address:port` (IPv6 in brackets). */
  address: string;
  folder: string;
  /** The login of this start: shown, never stored. */
  username: string;
  password: string;
  hostKeys: SftpHostKey[];
  allowWrite: boolean;
  maxUpload: number;
  maxTotalUpload: number;
  maxUploadFiles: number;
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
  ended: null | ServerEnd;
  connections: number;
  /** Connections from addresses not allowed, closed unanswered. */
  notAllowed: number;
  /** Connections closed for coming too fast or too many. */
  dropped: number;
  failedLogins: number;
  /** Addresses refused for failing to log in too often. */
  barred: string[];
  log: SftpLogEntry[];
}

/** What the start form offers. */
export interface SftpOffer {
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
export interface SftpStart {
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
export const sftp = $state<{ status: SftpStatus | null }>({ status: null });

let started: Promise<void> | null = null;

async function reload() {
  try {
    sftp.status = await invoke<SftpStatus | null>("sftp_status");
  } catch {
    // Kept as it was: the next change asks again.
  }
}

/** Follows the server; once per window. */
export function followSftp(): Promise<void> {
  started ??= (async () => {
    await listen("sftp-changed", () => void reload());
    await reload();
  })();
  return started;
}

/** Asks for the server's state again (the panel, as it opens). */
export function refreshSftp(): Promise<void> {
  return reload();
}

/** Whether `status` is of a server that listens now. */
export function sftpListening(status: SftpStatus | null): status is SftpStatus {
  return status !== null && status.ended === null;
}

export function sftpOffer(): Promise<SftpOffer> {
  return invoke<SftpOffer>("sftp_offer");
}

export async function startSftp(start: SftpStart): Promise<SftpStatus> {
  const status = await invoke<SftpStatus>("sftp_start", { ...start });
  sftp.status = status;
  return status;
}

export async function stopSftp(): Promise<void> {
  const status = await invoke<SftpStatus | null>("sftp_stop");
  if (status) sftp.status = status;
}

/** What a log line is about, in words. */
export const OPERATION_TEXT: Record<SftpOperation, string> = {
  connect: "Connect",
  login: "Login",
  fetch: "Fetch",
  upload: "Upload",
  list: "List",
  other: "Other",
};

/** A log line's result in words. */
export function sftpOutcomeText(outcome: SftpOutcome): string {
  switch (outcome.state) {
    case "inProgress":
      return `In progress, ${bytesText(outcome.bytes)}`;
    case "loggedIn":
      return "Logged in";
    case "sent":
      return `Sent, ${bytesText(outcome.bytes)}`;
    case "received":
      return `Received, ${bytesText(outcome.bytes)}, saved as ${outcome.savedAs}`;
    case "listed":
      return outcome.cut
        ? `Listed the first ${outcome.entries} entries`
        : `Listed, ${outcome.entries} ${outcome.entries === 1 ? "entry" : "entries"}`;
    case "refused":
      return `Refused: ${outcome.reason}`;
    case "failed":
      return `Failed after ${bytesText(outcome.bytes)}: ${outcome.reason}`;
  }
}

/** How a device fetches `file` from the server: `sftp://user@address/file`
 * (the port only when it is not 22). */
export function sftpExample(status: SftpStatus, file = "file.bin"): string {
  const port = status.address.slice(status.address.lastIndexOf(":") + 1);
  const host = status.address.slice(0, status.address.lastIndexOf(":"));
  return `sftp://${status.username}@${host}${port === "22" ? "" : `:${port}`}/${file}`;
}
