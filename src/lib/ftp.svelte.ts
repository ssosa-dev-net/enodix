// The temporary FTP server (#137): started by hand from the FTP panel,
// for one folder, on one address, for a limited time, with a login made
// for that start. The core runs it and keeps its log; this keeps every
// window's view of it, asked again whenever the shell says it changed
// (`ftp-changed`). FTP is not encrypted: the panel says so.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  outcomeText,
  type LoginServerLogEntry,
  type LoginServerOffer,
  type LoginServerStart,
  type LoginServerStatus,
} from "./serve";

/** The ports of the server's passive transfers. */
export interface PassivePorts {
  first: number;
  last: number;
}

/** The server as the core reports it. */
export interface FtpStatus extends LoginServerStatus {
  passivePorts: PassivePorts;
  /** Connections to a passive port from another address than the device
   * it was opened for, closed. */
  strangers: number;
}

/** What the start form offers. */
export interface FtpOffer extends LoginServerOffer {
  passivePorts: PassivePorts;
}

/** The server, running or the last one stopped; null: none yet. */
export const ftp = $state<{ status: FtpStatus | null }>({ status: null });

let started: Promise<void> | null = null;

async function reload() {
  try {
    ftp.status = await invoke<FtpStatus | null>("ftp_status");
  } catch {
    // Kept as it was: the next change asks again.
  }
}

/** Follows the server; once per window. */
export function followFtp(): Promise<void> {
  started ??= (async () => {
    await listen("ftp-changed", () => void reload());
    await reload();
  })();
  return started;
}

/** Asks for the server's state again (the panel, as it opens). */
export function refreshFtp(): Promise<void> {
  return reload();
}

/** Whether `status` is of a server that listens now. */
export function ftpListening(status: FtpStatus | null): status is FtpStatus {
  return status !== null && status.ended === null;
}

export function ftpOffer(): Promise<FtpOffer> {
  return invoke<FtpOffer>("ftp_offer");
}

export async function startFtp(start: LoginServerStart): Promise<FtpStatus> {
  const status = await invoke<FtpStatus>("ftp_start", { ...start });
  ftp.status = status;
  return status;
}

export async function stopFtp(): Promise<void> {
  const status = await invoke<FtpStatus | null>("ftp_stop");
  if (status) ftp.status = status;
}

/** How a device fetches `file` from the server:
 * `ftp://user:password@address/file` (the port only when it is not 21). */
export function ftpExample(status: FtpStatus, file = "file.bin"): string {
  const port = status.address.slice(status.address.lastIndexOf(":") + 1);
  const host = status.address.slice(0, status.address.lastIndexOf(":"));
  return `ftp://${status.username}:${status.password}@${host}${port === "21" ? "" : `:${port}`}/${file}`;
}

/** A log line's result in words; a file carried in ASCII with what that
 * may do to it. */
export function ftpOutcomeText(entry: LoginServerLogEntry): string {
  const text = outcomeText(entry.outcome);
  const carried =
    entry.outcome.state === "sent" || entry.outcome.state === "received";
  return entry.ascii && carried
    ? `${text}. In ASCII mode: unchanged here, but the device may have changed its line ends, which damages an image. Set it to binary for one`
    : text;
}
