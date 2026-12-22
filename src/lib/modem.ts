// XMODEM, YMODEM and ZMODEM transfers on a session to a device: a serial
// line (#47, #135), or a console server's port over telnet, raw TCP or SSH
// (#136). The core runs the protocol over the session's line
// (`enodix_core::session::modem`); this starts and cancels one, and follows
// its progress, which the shell tells every window as `session-transfer`
// events (each window keeps those of the sessions it shows). A device's
// `sz` or `rz` starting comes as a `session-zmodem-offer`: only an offer,
// which the user takes up or turns down.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";

export type ModemProtocol =
  "xmodem" | "xmodemCrc" | "xmodem1k" | "ymodem" | "zmodem";

/** The protocols, as the transfer form offers them. */
export const MODEM_PROTOCOLS: {
  id: ModemProtocol;
  name: string;
  hint: string;
}[] = [
  {
    id: "xmodem1k",
    name: "XMODEM-1K",
    hint: "1 KiB blocks with a CRC: what most boot loaders take",
  },
  {
    id: "xmodemCrc",
    name: "XMODEM-CRC",
    hint: "128-byte blocks with a CRC",
  },
  {
    id: "xmodem",
    name: "XMODEM",
    hint: "128-byte blocks with a checksum, for old devices",
  },
  {
    id: "ymodem",
    name: "YMODEM",
    hint: "Sends each file's name and size; several files at once",
  },
  {
    id: "zmodem",
    name: "ZMODEM",
    hint: "What sz and rz speak: names, sizes, several files, and it resumes",
  },
];

/** The protocols a session of this transport speaks: all of them to a
 * device, none in a local shell. */
export function protocolsFor(transport: string): ModemProtocol[] {
  return ["serial", "telnet", "raw", "ssh"].includes(transport)
    ? MODEM_PROTOCOLS.map((p) => p.id)
    : [];
}

/** The protocol the form starts with: over SSH the other end is mostly a
 * shell with `rz` and `sz`, on a console line mostly a boot loader. */
export const usualProtocol = (transport: string): ModemProtocol =>
  transport === "ssh" ? "zmodem" : "xmodem1k";

/** Whether the protocol sends several files, each with its name. */
export const sendsNames = (protocol: ModemProtocol) =>
  protocol === "ymodem" || protocol === "zmodem";

export const protocolName = (id: ModemProtocol) =>
  MODEM_PROTOCOLS.find((protocol) => protocol.id === id)?.name ?? id;

export type TransferAction =
  { kind: "send"; path: string[] } | { kind: "receive"; path: string };

export type TransferState =
  | { kind: "waiting" }
  | { kind: "running" }
  | { kind: "done" }
  | { kind: "cancelled"; byDevice: boolean }
  | { kind: "failed"; reason: string };

/** How a transfer stands, as the core reports it. */
export interface TransferStatus {
  direction: "send" | "receive";
  protocol: ModemProtocol;
  state: TransferState;
  /** The file being moved now (its name). */
  file: string | null;
  fileBytes: number;
  fileSize: number | null;
  filesDone: number;
  /** Files to send in all (sending only). */
  filesTotal: number | null;
  bytes: number;
  blocks: number;
  retries: number;
  /** The files written, receiving. */
  saved: string[];
  /** ZMODEM and YMODEM: files refused or skipped, each as `name: why`
   * (the first 100). */
  skipped: string[];
  /** How many files were refused or skipped, however many (#351). */
  filesSkipped?: number;
  /** ZMODEM receiving with resume: part files kept to go on with. */
  kept: string[];
  /** Receiving: the limits as they stand (#351). */
  limits?: { bytes: number; files: number; keepFree: number } | null;
  /** ZMODEM receiving: what the device said its batch holds. */
  announced?: { files: number; bytes: number } | null;
  /** ZMODEM and YMODEM receiving: what the user is asked now. */
  question?: TransferQuestion | null;
}

/** What a receive takes before it asks again (#351), or for XMODEM, which
 * says no size, ends: the core's `ReceiveLimits`, which the form shows and
 * every receive sends. */
export const RECEIVE_LIMITS = { bytes: 1024 * 1024 * 1024, files: 100 };

/** What a ZMODEM or YMODEM receive asks, the device's next file held
 * meanwhile. */
export type TransferQuestion =
  | { kind: "moreFiles"; id: number; files: number }
  | {
      kind: "larger";
      id: number;
      file: string;
      /** Null: the device states no size (and nothing is left). */
      size: number | null;
      left: number;
    };

export const transferEnded = (status: TransferStatus) =>
  status.state.kind !== "waiting" && status.state.kind !== "running";

/** Starts a transfer on the session `id`; rejects with the reason
 * it could not start (a file that cannot be read, say). */
export function startTransfer(
  id: number,
  protocol: ModemProtocol,
  action: TransferAction,
  resume = false,
): Promise<void> {
  return invoke("session_transfer_start", {
    id,
    request: { protocol, action, resume, limits: RECEIVE_LIMITS },
  });
}

/** Stops the transfer running on the session `id`. */
export function cancelTransfer(id: number): Promise<void> {
  return invoke("session_transfer_cancel", { id });
}

/** Answers the question `question` the receive on the session `id` asks
 * (#351): yes takes more files or the larger file; no stops, or skips that
 * file (ZMODEM). The core drops an answer to any other question. */
export function answerTransfer(
  id: number,
  question: number,
  yes: boolean,
): Promise<void> {
  return invoke("session_transfer_answer", { id, question, yes });
}

/** Turns down the ZMODEM transfer the session `id` offered: the device's
 * `sz` or `rz` is told to stop. */
export function refuseZmodem(id: number): Promise<void> {
  return invoke("session_zmodem_refuse", { id });
}

/** Calls `handler` each time the device on the session `id` starts `sz`
 * (the app would receive) or `rz` (it would send), and with `null` when
 * that offer closed by itself (the program is over: the bar goes). */
export function followZmodemOffers(
  id: number,
  handler: (direction: "send" | "receive" | null) => void,
): Promise<UnlistenFn> {
  return listen<{ id: number; direction: "send" | "receive" | null }>(
    "session-zmodem-offer",
    (event) => {
      if (event.payload.id === id) handler(event.payload.direction);
    },
  );
}

/** Calls `handler` with each status of the transfers on the session `id`. */
export function followTransfers(
  id: number,
  handler: (status: TransferStatus) => void,
): Promise<UnlistenFn> {
  return listen<{ id: number; status: TransferStatus }>(
    "session-transfer",
    (event) => {
      if (event.payload.id === id) handler(event.payload.status);
    },
  );
}

/** Asks for the files to send: one, or several for YMODEM and ZMODEM. */
export async function pickFilesToSend(several: boolean): Promise<string[]> {
  const picked = await open({
    title: several ? "Files to send" : "File to send",
    multiple: several,
  });
  if (picked === null) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** Asks where to receive into: a file for XMODEM (it sends no name), a
 * folder for YMODEM and ZMODEM. */
export async function pickReceiveTarget(
  protocol: ModemProtocol,
): Promise<string | null> {
  if (sendsNames(protocol)) {
    const folder = await open({
      directory: true,
      title: "Folder to receive the files into",
    });
    return typeof folder === "string" ? folder : null;
  }
  return save({ title: "Save the received file as" });
}

/** The last part of a path, as the form shows a picked file. */
export function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
