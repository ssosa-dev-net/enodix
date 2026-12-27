// The Files tab's IPC (#103, #106): a browser of one host's files over
// SFTP (or, without SFTP, transfers by path over SCP), in the core
// (`enodix_core::files::FileBrowsers`), and its transfers. Its events
// arrive on a Channel; each call adding transfers gives another for their
// states. The shell closes them with `files_close_host` or with the window.

import { dateTimeText } from "./when";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { AddressChange } from "./credentials";
import type { TypedLogin } from "./tabLogin";
import type { HostKeyDecision, HostKeyQuestion, LoginPrompt } from "./session";
import { hostSavesDone } from "./hostSaves";
import type { WorkspaceRoot } from "./madeFor";

export type EntryKind = "file" | "folder" | "link" | "other";

/** A file or folder as a listing gives it; a device may leave any detail
 * out. */
export interface RemoteEntry {
  name: string;
  kind: EntryKind;
  /** In bytes. */
  size: number | null;
  /** Seconds since 1970. */
  modified: number | null;
  /** As `ls` shows them: `rwxr-xr-x`. */
  permissions: string | null;
}

/** The free and total space of the file system holding a folder, as the
 * device says it (#167). Null is unknown, never a guess. */
export interface Space {
  free: number;
  total: number;
}

/** The numbers of an upload the device has no room for (#167). */
export interface NotEnoughSpace {
  free: number;
  needed: number;
}

/** One folder: folders first, then files, each by name. */
export interface Listing {
  folder: string;
  /** Null at the top. */
  parent: string | null;
  entries: RemoteEntry[];
}

export type BrowserEvent =
  | { kind: "hostKey"; question: HostKeyQuestion }
  | { kind: "prompt"; prompt: LoginPrompt }
  /** Something the login tells the user that ends nothing (a key
   * passphrase that could not be saved in the profile). */
  | { kind: "notice"; text: string }
  /** What the login waits for (a touch of the security key), null once
   * that is over. Also for a transfer's own login, over SCP. */
  | { kind: "waiting"; text: string | null }
  /** `kept`: the core kept the login typed for it, to connect again. */
  | {
      kind: "connected";
      listing: Listing;
      notice: string | null;
      kept: boolean;
    }
  | {
      kind: "transferOnly";
      reason: string;
      hint: string | null;
      folder: string | null;
      /** Its folders can be read with `dir` (`listByCommand`, #689). */
      lists: boolean;
      kept: boolean;
    }
  /** `kept`: as above; false once a device may have refused it. */
  | { kind: "failed"; reason: string; kept: boolean }
  /** The connection ended, or over SCP the login its transfers use was
   * dropped. `kept`: as above. */
  | { kind: "lost"; reason: string; kept: boolean }
  /** A transfer's question went unanswered (the transfer was cancelled,
   * or its connection gave up): it comes off the tab. */
  | { kind: "questionClosed" };

/** Opens a browser on the host `host`, in place of the tab's browser
 * `before`: with the typed `credentials`, else the ones the core kept from
 * `before`, else the host's stored profile. It starts in `folder` or the
 * host's platform file folder or the login's folder. Returns its id.
 * Refused as a terminal's reconnect is (`reconnectFailure`), `before` left
 * as it is: kept ones go to a new address only once it is among
 * `confirmed`. */
export async function openFiles(
  workspace: WorkspaceRoot,
  host: string,
  credentials: TypedLogin | null,
  folder: string | null,
  before: number | null,
  confirmed: AddressChange[],
  onevent: (event: BrowserEvent) => void,
) {
  await hostSavesDone();
  return invoke<number>("files_open", {
    workspace,
    host,
    credentials,
    folder,
    before,
    confirmed,
    onEvent: new Channel<BrowserEvent>(onevent),
  });
}

/** Answers the login prompt `question` (its `id`, #98). */
export const answerFiles = (id: number, question: number, answers: string[]) =>
  invoke<void>("files_answer", { id, question, answers });

/** Decides the host-key question `question` (its `id`, #98). */
export const decideFilesHostKey = (
  id: number,
  question: number,
  decision: HostKeyDecision,
) => invoke<void>("files_decide_host_key", { id, question, decision });

export const cancelFiles = (id: number) => invoke<void>("files_cancel", { id });

export const closeFiles = (id: number) => invoke<void>("files_close", { id });

/** `path` as typed while `folder` was shown ("" = `folder` again). */
export const listFiles = (id: number, folder: string, path: string) =>
  invoke<Listing>("files_list", { id, folder, path });

/** The free and total space of `folder`, where the device says (#167). */
export const folderSpace = (id: number, folder: string) =>
  invoke<Space | null>("files_space", { id, folder });

/** A file or folder as the device's `dir` lists it (#689). */
export interface DirEntry {
  name: string;
  kind: EntryKind;
  size: number;
  /** In the device's own words and by its clock; null without a date. */
  modified: string | null;
}

/** What `dir` came to: a folder, or an answer the core did not understand
 * whole, with why and the device's text. */
export type DirAnswer =
  | {
      kind: "listed";
      listing: {
        folder: string;
        /** Null at the top of a file system. */
        parent: string | null;
        entries: DirEntry[];
        space: Space | null;
      };
    }
  | { kind: "unread"; reason: string; text: string };

/** An answer, and when it came. */
export interface Dir {
  answer: DirAnswer;
  at: Date;
}

/** Lists `path` (`flash:`, `flash:/images`) on a device with no SFTP from
 * what its `dir` prints: one more login, with its questions (#689). */
export const listByCommand = (id: number, path: string) =>
  invoke<DirAnswer>("files_list_by_command", { id, path });

/** Something in a folder that will not go, and why (#165). */
export interface Skipped {
  /** Its path inside the folder, with `/` between the parts. */
  path: string;
  reason: string;
}

/** A file or folder that did not go, and why. */
export interface FolderFailure {
  path: string;
  reason: string;
}

/** What a folder transfer would do, worked out before anything moves. */
export interface FolderPlan {
  id: number;
  direction: Direction;
  name: string;
  source: string;
  target: string;
  files: number;
  /** Folders to make, the top one included (none over SCP). */
  folders: number;
  bytes: number;
  skipped: Skipped[];
  /** How many in all; `skipped` holds the first 200. */
  skippedCount: number;
  notEnoughSpace: NotEnoughSpace | null;
  /** Said when the plan is not what is expected, as over SCP. */
  note: string | null;
}

export interface FolderStarted {
  run: number;
  added: Added[];
  failures: FolderFailure[];
  /** How many in all; `failures` holds the first 200. */
  failureCount: number;
}

export interface FolderSummary {
  done: number;
  bytes: number;
  failed: FolderFailure[];
  failedCount: number;
  cancelled: number;
  skipped: Skipped[];
  skippedCount: number;
  /** Files saved under a numbered name, as theirs was taken (#524). */
  renamed: Skipped[];
  renamedCount: number;
  /** A synchronisation's deletions made (files and folders). */
  deleted: number;
  /** Why deletions that were said yes to were held back. */
  deletesHeld: string | null;
}

/** What uploading the local folder `local` into `folder` would do (#165). */
export const planUploadFolder = (id: number, folder: string, local: string) =>
  invoke<FolderPlan>("files_plan_upload_folder", { id, folder, local });

/** What downloading the folder `name` of `folder` into `into` would do. */
export const planDownloadFolder = (
  id: number,
  folder: string,
  name: string,
  into: string,
) =>
  invoke<FolderPlan>("files_plan_download_folder", {
    id,
    folder,
    name,
    into,
  });

export const discardFolderPlan = (plan: number) =>
  invoke<void>("files_discard_plan", { plan });

/** Does what a confirmed plan said; `anyway` goes on over the device's
 * word that it has no room. */
export const startFolder = (
  plan: number,
  anyway: boolean,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<FolderStarted>("files_start_folder", {
    plan,
    anyway,
    onUpdate: updates(onupdate),
  });

/** Which way a synchronisation goes (#165): up and down make one side match
 * the other; both copies what is missing and the newer file. */
export type SyncMode = "up" | "down" | "both";

export type SyncReason =
  | "new"
  | "size"
  | "newer"
  | "targetNewer"
  /** Its last upload failed its checksum or was cut short: sent again (#522, #659). */
  | "failedCheck";

export interface SyncItem {
  path: string;
  size: number;
  reason: SyncReason;
}

export interface SyncDelete {
  path: string;
  side: "local" | "remote";
  folder: boolean;
  size: number;
}

/** What a synchronisation would do; the lists hold the first 200 and the
 * counts are all. */
export interface SyncPlan {
  id: number;
  mode: SyncMode;
  /** Whether the plan holds deletions. */
  delete: boolean;
  local: string;
  remote: string;
  up: SyncItem[];
  upCount: number;
  upBytes: number;
  down: SyncItem[];
  downCount: number;
  downBytes: number;
  foldersUp: number;
  foldersDown: number;
  deletes: SyncDelete[];
  deleteCount: number;
  deleteBytes: number;
  same: number;
  /** Files copied that replace a newer file on the other side. */
  targetNewer: number;
  /** Only on the target and left there, as deleting is off. */
  extra: number;
  skipped: Skipped[];
  skippedCount: number;
  notEnoughSpace: NotEnoughSpace | null;
  /** Both ways only: why the clocks look wrong. The plan starts only with
   * its own yes (`startSync`'s `clocks`, #359). */
  clockWarning: string | null;
}

/** Compares the local folder with the device's `folder`, moving nothing. */
export const planSync = (
  id: number,
  folder: string,
  local: string,
  mode: SyncMode,
  del: boolean,
) =>
  invoke<SyncPlan>("files_plan_sync", {
    id,
    folder,
    local,
    mode,
    delete: del,
  });

/** Does what a confirmed comparison said. `del` is the separate yes to its
 * deletions; without it only the copies are made. `clocks` is the yes to
 * the plan's warning about the clocks (#359). */
export const startSync = (
  plan: number,
  anyway: boolean,
  del: boolean,
  clocks: boolean,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<FolderStarted>("files_start_sync", {
    plan,
    anyway,
    delete: del,
    clocks,
    onUpdate: updates(onupdate),
  });

/** Stops a started folder whole: what has not begun never starts. */
export const cancelFolder = (run: number) =>
  invoke<number>("files_cancel_folder", { run });

/** Resolves when every file of the folder has ended. */
export const folderSummary = (run: number) =>
  invoke<FolderSummary | null>("files_folder_summary", { run });

export const renameFile = (
  id: number,
  folder: string,
  from: string,
  to: string,
) => invoke<Listing>("files_rename", { id, folder, from, to });

export const deleteFile = (
  id: number,
  folder: string,
  name: string,
  kind: EntryKind,
) => invoke<Listing>("files_delete", { id, folder, name, kind });

export const makeFolder = (id: number, folder: string, name: string) =>
  invoke<Listing>("files_make_folder", { id, folder, name });

/** What a device says of a file's permissions (#167). */
export interface Permissions {
  /** The mode's bits, 0 to 0o7777. */
  mode: number;
  /** The nine bits as `ls` shows them: `rwxr-xr-x`. */
  text: string;
  /** Four octal digits: `0644`. */
  octal: string;
  /** The owner's name, or its number when the device gives no name. */
  owner: string | null;
  group: string | null;
  kind: EntryKind;
}

/** The permissions of `name` in `folder`: refused over SCP, which has no
 * SFTP, with the reason. */
export const filePermissions = (id: number, folder: string, name: string) =>
  invoke<Permissions>("files_permissions", { id, folder, name });

/** Sets the mode of `name` in `folder` (0 to 0o7777); gives what the
 * device holds afterwards. */
export const setFilePermissions = (
  id: number,
  folder: string,
  name: string,
  mode: number,
) => invoke<Permissions>("files_set_permissions", { id, folder, name, mode });

/** Whether this browser's SFTP transfers keep the files' modification time
 * (on as a browser opens). */
export const setKeepTimes = (id: number, keep: boolean) =>
  invoke<void>("files_set_keep_times", { id, keep });

/** Whether this browser's SCP transfers send `-p` to keep the files' time
 * (off as a browser opens: some devices refuse the flag). */
export const setKeepTimesScp = (id: number, keep: boolean) =>
  invoke<void>("files_set_keep_times_scp", { id, keep });

/** How many transfers this browser's host runs at once, 1 to 8 (3 as a
 * browser opens). */
export const setParallel = (id: number, count: number) =>
  invoke<void>("files_set_parallel", { id, count });

/** How many transfers this browser's host runs at once now: the choice, or
 * the default of its protocol (3 over SFTP, 1 over SCP), or what a device
 * that refused an extra session was lowered to. */
export const getParallel = (id: number) =>
  invoke<number>("files_parallel", { id });

/** The default and the largest number of transfers a host runs at once. */
export const PARALLEL_DEFAULT = 3;
export const PARALLEL_MAX = 8;

/** `bytes` as a person reads it. */
export function sizeText(bytes: number | null): string {
  if (bytes === null) return "";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value < 10 ? 1 : 0)} ${units[unit]}`;
}

/** Two sizes to set side by side: as `sizeText`, but exact bytes when they
 * would round to the same text, so the two are never shown as equal. */
export function sizeTexts(a: number, b: number): [string, string] {
  const [x, y] = [sizeText(a), sizeText(b)];
  if (a === b || x !== y) return [x, y];
  return [`${a.toLocaleString("en-US")} B`, `${b.toLocaleString("en-US")} B`];
}

/** A modification time, in this computer's time. */
export function timeText(seconds: number | null): string {
  return seconds === null ? "" : dateTimeText(new Date(seconds * 1000));
}

export type Direction = "upload" | "download";

/** A transfer the tab added. */
export interface Added {
  id: number;
  direction: Direction;
  /** The file's name. */
  name: string;
  /** Its path on the device. */
  remote: string;
  /** The local file. */
  local: string;
  /** The numbered name a download gets here when its own is taken, by a file
   * it may not replace or by another download on its way (#524). */
  savedAs: string | null;
  /** Said when the transfer fails or is cancelled and cannot go on from
   * where it stopped: over SCP, that it starts again (#164). */
  resumeNote: string | null;
}

/** What the check of an upload on the device said (#166). */
export type Verification =
  | { kind: "off" }
  | { kind: "verified"; algorithm: string; hash: string }
  | { kind: "notVerified"; reason: string };

/** The two checksums of an upload that did not arrive as it was sent. */
export interface ChecksumMismatch {
  algorithm: string;
  /** The local file's. */
  sent: string;
  /** The device's. */
  device: string;
}

/** Where a transfer is, in the core's words. */
export type TransferState =
  | { kind: "waiting" }
  | { kind: "connecting" }
  | { kind: "running"; done: number; total: number | null }
  /** Sent, and being checked on the device (#166). */
  | { kind: "verifying" }
  | {
      kind: "done";
      bytes: number;
      hashes: { md5: string; sha256: string } | null;
      size: string;
      checked: boolean;
      /** How it came to be at its name, when that is worth saying (#168). */
      placed: string | null;
      /** What the check of the upload on the device said (#166). */
      verification: Verification;
      /** Why the file's modification time was not kept, when it was asked
       * to be and was not (#167). */
      time: string | null;
      /** A resume whose part was no longer the file's sent the whole file
       * again: why (#359). */
      restarted: string | null;
    }
  | {
      kind: "failed";
      reason: string;
      hint: string | null;
      partial: string;
      /** The file could only be overwritten in place (the device cannot
       * rename, or it is behind a link, #639), which was not allowed:
       * `sendFileInPlace` allows it (#168). */
      inPlaceOnly: boolean;
      /** An upload the device said it has no room for, before a byte was
       * sent: `sendFileAnyway` sends it (#167). */
      notEnoughSpace: NotEnoughSpace | null;
      /** The partial file was kept: `resumeTransfer` goes on from it
       * (#164). */
      resumable: boolean;
      /** For an upload whose checksum on the device differs: both values
       * (#166). */
      checksum: ChecksumMismatch | null;
      /** A synchronisation's copy left out because its target changed
       * since the comparison (#359): not a failure. */
      leftOut: boolean;
    }
  | { kind: "cancelled"; partial: string; resumable: boolean };

export interface TransferUpdate {
  id: number;
  state: TransferState;
}

const updates = (onupdate: (update: TransferUpdate) => void) =>
  new Channel<TransferUpdate>(onupdate);

/** Uploads the local files `paths` into `folder` on the device. */
export const uploadFiles = (
  id: number,
  folder: string,
  paths: string[],
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added[]>("files_upload", {
    id,
    folder,
    paths,
    onUpdate: updates(onupdate),
  });

/** Downloads the files `names` in `folder` into the local folder `into`,
 * replacing only those of `replace`: any other whose name is taken there
 * gets a numbered name (#524). */
export const downloadFiles = (
  id: number,
  folder: string,
  names: string[],
  into: string,
  replace: string[],
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added[]>("files_download", {
    id,
    folder,
    names,
    into,
    replace,
    onUpdate: updates(onupdate),
  });

/** Sends the local file `local` to the device path `remote` (SCP form). */
export const sendFile = (
  id: number,
  local: string,
  remote: string,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added>("files_send", {
    id,
    local,
    remote,
    onUpdate: updates(onupdate),
  });

/** As `sendFile`, overwriting the file in place on a device that cannot
 * rename (the answer to a failed upload that says so). */
export const sendFileInPlace = (
  id: number,
  local: string,
  remote: string,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added>("files_send_in_place", {
    id,
    local,
    remote,
    onUpdate: updates(onupdate),
  });

/** As `sendFile`, whatever the device says about its free space (the
 * answer to an upload that does not fit, #167). */
export const sendFileAnyway = (
  id: number,
  local: string,
  remote: string,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added>("files_send_anyway", {
    id,
    local,
    remote,
    onUpdate: updates(onupdate),
  });

/** Fetches the device path `remote` into the local folder `into`, replacing
 * a file of its name only when `replace` (#524). */
export const fetchFile = (
  id: number,
  remote: string,
  into: string,
  replace: boolean,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added>("files_fetch", {
    id,
    remote,
    into,
    replace,
    onUpdate: updates(onupdate),
  });

/** Which of `names` are in `folder` on the device (none over SCP). */
export const presentFiles = (id: number, folder: string, names: string[]) =>
  invoke<string[]>("files_present", { id, folder, names });

/** A file or folder of this computer, in the local pane (#167). */
export interface LocalEntry {
  name: string;
  /** Its whole path, as this system writes it: what an upload is given. */
  path: string;
  kind: EntryKind;
  size: number | null;
  modified: number | null;
}

/** One local folder: folders first, then files, each by name. */
export interface LocalListing {
  folder: string;
  /** Null at a root (`/`, `C:\`). */
  parent: string | null;
  entries: LocalEntry[];
  /** Entries left out because their names are not text. */
  unnamed: number;
  /** Entries the system would not give. */
  unreadable: number;
  /** Entries beyond the first ones listed, left out. */
  cut: number;
}

/** The local folder `path` as typed while `folder` was shown ("" = `folder`
 * again); with no `folder`, the home folder. */
export const listLocal = (folder: string | null, path: string) =>
  invoke<LocalListing>("files_list_local", { folder, path });

/** The tops of this computer's folders (the drives on Windows). */
export const localRoots = () => invoke<string[]>("files_local_roots");

/** Which of `names` a download into the local folder `folder` would replace
 * (not one another download is on its way to, #524). */
export const existingLocally = (folder: string, names: string[]) =>
  invoke<string[]>("files_existing_locally", { folder, names });

/** What the part a failed or cancelled transfer kept holds, compared with
 * the device's side without moving a byte (#164). */
export interface ResumeOffer {
  /** Where the transfer would go on from. */
  bytes: number;
  /** The file's size (0 when the device does not give it). */
  total: number;
  /** How many bytes at the end of the part were read back from both sides
   * and found equal. */
  compared: number;
  /** The part cannot be gone on from (the file changed since it was
   * started, or its bytes are not the file's): resuming sends the whole
   * file again, and this says why (#359). */
  startsOver: string | null;
}

export const checkResume = (transfer: number) =>
  invoke<ResumeOffer>("files_check_resume", { transfer });

/** As `resumeTransfer`, whatever the device says about its free space (#167). */
export const resumeTransferAnyway = (
  transfer: number,
  onupdate: (update: TransferUpdate) => void,
) =>
  invoke<Added>("files_resume_anyway", {
    transfer,
    onUpdate: updates(onupdate),
  });

/** Goes on with a failed or cancelled transfer from its kept part. */
export const resumeTransfer = (
  transfer: number,
  onupdate: (update: TransferUpdate) => void,
) => invoke<Added>("files_resume", { transfer, onUpdate: updates(onupdate) });

export const cancelTransfer = (transfer: number) =>
  invoke<boolean>("files_cancel_transfer", { transfer });

/** The host's Files tab closed, whose last browser was `browser`: its
 * browsers and transfers go. */
export const closeFilesHost = (host: string, browser: number) =>
  invoke<void>("files_close_host", { host, browser });

/** `name` in `folder`, as the device writes paths (the core's
 * `join_path`). */
export function joinPath(folder: string, name: string): string {
  return folder.endsWith("/") || folder.endsWith(":")
    ? `${folder}${name}`
    : `${folder}/${name}`;
}

/** A local path's last part. */
export function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** How a text file's bytes were written, kept to write it back (#167). */
export interface EditFormat {
  encoding: "utf8" | "utf8Bom" | "utf16Le" | "utf16Be";
  lineEnding: "lf" | "crLf" | "cr";
  /** The file mixed line endings: Save writes `lineEnding` on every line. */
  mixed: boolean;
}

/** A file as it was on the device when opened, to tell a change by. */
export interface FileVersion {
  size: number;
  /** Seconds since 1970; null over SCP. */
  modified: number | null;
  sha256: string;
}

/** A file opened for editing (#167). */
export interface EditOpened {
  path: string;
  name: string;
  /** With `\n` between lines. */
  text: string;
  format: EditFormat;
  version: FileVersion;
  /** What to say about writing it back, before the user saves. */
  notice: string | null;
}

/** What Save asks for beyond the text. */
export interface SaveOptions {
  /** Write over a file that changed on the device meanwhile. */
  overwrite: boolean;
  /** Write directly, on a device that cannot rename. */
  direct: boolean;
}

export type SaveOutcome =
  | { kind: "saved"; version: FileVersion; note: string | null }
  | { kind: "changed"; reason: string }
  | { kind: "unread"; reason: string }
  | { kind: "directOnly"; reason: string };

/** The editor opens files up to this size (the core's `EDIT_MAX_BYTES`). */
export const EDIT_MAX_BYTES = 1024 * 1024;

/** Opens the text file `path` on the device for editing: refused, with the
 * reason, for a binary file or one over the limit. */
export const openForEdit = (id: number, path: string) =>
  invoke<EditOpened>("files_edit_open", { id, path });

/** Writes the edited `text` back to `path`. */
export const saveEdit = (
  id: number,
  path: string,
  text: string,
  format: EditFormat,
  opened: FileVersion,
  options: SaveOptions,
) =>
  invoke<SaveOutcome>("files_edit_save", {
    id,
    path,
    text,
    format,
    opened,
    options,
  });

/** The encoding and line ending as the editor's status line says them. */
export function formatText(format: EditFormat): string {
  const encoding = {
    utf8: "UTF-8",
    utf8Bom: "UTF-8 with BOM",
    utf16Le: "UTF-16 LE",
    utf16Be: "UTF-16 BE",
  }[format.encoding];
  const ending = { lf: "LF", crLf: "CRLF", cr: "CR" }[format.lineEnding];
  return `${encoding}, ${ending}`;
}
