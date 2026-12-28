// The temporary SFTP server (#137): started by hand from the SFTP panel,
// for one folder, on one address, for a limited time, with a login made
// for that start. The core runs it and keeps its log; this keeps every
// window's view of it, asked again whenever the shell says it changed
// (`sftp-changed`).

import { invoke } from "@tauri-apps/api/core";
import { serverStore } from "./serverStore.svelte";
import type {
  LoginServerOffer,
  LoginServerStart,
  LoginServerStatus,
} from "./serve";

/** A host key of the server, as a device shows it. */
export interface SftpHostKey {
  algorithm: string;
  /** `SHA256:...`. */
  fingerprint: string;
}

/** The server as the core reports it. */
export interface SftpStatus extends LoginServerStatus {
  hostKeys: SftpHostKey[];
}

const store = serverStore<SftpStatus>({
  status: "sftp_status",
  stop: "sftp_stop",
  changed: "sftp-changed",
});

/** The server, running or the last one stopped; null: none yet. */
export const sftp = store.server;
export const followSftp = store.follow;
export const refreshSftp = store.refresh;
export const stopSftp = store.stop;

export function sftpOffer(): Promise<LoginServerOffer> {
  return invoke<LoginServerOffer>("sftp_offer");
}

export async function startSftp(start: LoginServerStart): Promise<SftpStatus> {
  const status = await invoke<SftpStatus>("sftp_start", { ...start });
  sftp.status = status;
  return status;
}

/** How a device fetches `file` from the server: `sftp://user@address/file`
 * (the port only when it is not 22). */
export function sftpExample(status: SftpStatus, file = "file.bin"): string {
  const port = status.address.slice(status.address.lastIndexOf(":") + 1);
  const host = status.address.slice(0, status.address.lastIndexOf(":"));
  return `sftp://${status.username}@${host}${port === "22" ? "" : `:${port}`}/${file}`;
}
