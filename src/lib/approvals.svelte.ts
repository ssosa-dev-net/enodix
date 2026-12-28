// The approvals kept on this computer (#211): the wrappers around the
// shell's commands. The core lists every kind, says what each covers and
// takes them back; here they are only shown.

import { invoke } from "@tauri-apps/api/core";

export type ApprovalKind =
  | "platform"
  | "loginBackup"
  | "logFolder"
  | "caFile"
  | "proxyCommand"
  | "antiIdleText"
  | "breakSequence"
  | "retention"
  | "fileJob"
  | "gitFolder"
  | "localSnippet"
  | "agentForwarding"
  | "x11Forwarding"
  | "portForward";

export interface KeptApproval {
  /** What identifies it, to take it back. */
  id: string;
  kind: ApprovalKind;
  title: string;
  /** What it lets happen, as a sentence. */
  allows: string;
  /** Exactly what it covers, hidden characters written out by the core. */
  covers: { label: string; value: string }[];
  /** When it was given (RFC 3339); null when that was not recorded. */
  given: string | null;
  /** Why it covers nothing any more, or what is wrong with it. */
  note: string | null;
}

/** A file of approvals something went wrong with. */
export interface ApprovalFileError {
  file: string;
  reason: string;
}

export interface ApprovalList {
  approvals: KeptApproval[];
  /** Files that could not be read: nothing in them counts. */
  unreadable: ApprovalFileError[];
  /** What a newer version of the app keeps there, which this one cannot
   * show. */
  unknown: { file: string; names: string[] }[];
}

export interface TakenBack {
  taken: number;
  failed: ApprovalFileError[];
}

/** Why an approval was not taken back; `gone`: it was no longer kept. */
export interface NotTakenBack {
  gone: boolean;
  message: string;
}

/** Bumped when an approval is taken back in this window, or given outside a
 * session's own questions (those the core keeps by itself once answered),
 * so that whatever shows one reads it again. */
export const approvalChanges = $state({ count: 0 });

export function approvalsChanged() {
  approvalChanges.count += 1;
}

export function listApprovals(): Promise<ApprovalList> {
  return invoke<ApprovalList>("approvals_list");
}

/** Takes one approval back; rejects with a `NotTakenBack`. */
export function takeBack(approval: KeptApproval): Promise<void> {
  return invoke("approval_take_back", {
    kind: approval.kind,
    id: approval.id,
  });
}

export function takeAllBack(): Promise<TakenBack> {
  return invoke<TakenBack>("approvals_take_back_all");
}
