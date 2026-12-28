// The temporary FTP server (#137): started by hand from the FTP panel,
// for one folder, on one address, for a limited time, with a login made
// for that start. The core runs it and keeps its log; this keeps every
// window's view of it, asked again whenever the shell says it changed
// (`ftp-changed`). FTP is not encrypted: the panel says so.

import { invoke } from "@tauri-apps/api/core";
import { serverStore } from "./serverStore.svelte";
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

const store = serverStore<FtpStatus>({
  status: "ftp_status",
  stop: "ftp_stop",
  changed: "ftp-changed",
});

/** The server, running or the last one stopped; null: none yet. */
export const ftp = store.server;
export const followFtp = store.follow;
export const refreshFtp = store.refresh;
export const ftpListening: (status: FtpStatus | null) => status is FtpStatus =
  store.listening;
export const stopFtp = store.stop;

export function ftpOffer(): Promise<FtpOffer> {
  return invoke<FtpOffer>("ftp_offer");
}

export async function startFtp(start: LoginServerStart): Promise<FtpStatus> {
  const status = await invoke<FtpStatus>("ftp_start", { ...start });
  ftp.status = status;
  return status;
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
