// Paste safety, as the core decides it (`enodix_core::paste`): how a
// paste or snippet is split into lines, whether the user confirms it first,
// and the delay between its lines.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { TabId } from "./layout";
import { preferencesSaved } from "./preferences.svelte";
import type { Environment, PasteSafety } from "./workspace";

export interface PastePlan {
  /** Each with its own line break; the last one may have none. */
  lines: string[];
  /** Whether the user must confirm it before any line is sent. */
  confirm: boolean;
  /** Milliseconds to wait between two lines. */
  lineDelayMs: number;
  /** Seconds to wait for the device's prompt after each line, at most; 0:
   * do not (#115). */
  waitPromptSecs: number;
  /** The text as the question shows it: control characters as `^[`, `^H`. */
  shown: string;
  /** The paste holds control characters other than tab and line breaks. */
  controls: boolean;
  /** The lines that hold them, each with them named (the first 20), so
   * the question says which and where however long the paste (#255).
   * Absent from a plan made before. */
  controlLines?: ControlLine[];
  /** How many lines hold them, however many. */
  controlLineCount?: number;
  /** The bracketed-paste end marker was in it and is not sent. */
  markerRemoved: boolean;
  /** The characters the device's encoding cannot hold (each would be sent
   * as `?`), each once; the paste is then refused whole. */
  unencodable: string;
  /** Those characters as the user can read them (`€ (U+20AC)`, `U+200B`):
   * an invisible or right-to-left one is named by its code, never drawn. */
  unencodableShown: string;
  /** The lines, sent with their line break, that run a command the
   * command guard knows (#120): when it asks, the question names them. */
  guarded: GuardHit[];
  /** The text is the user's own mapping of a key, as the core found it in
   * the keymap (#374, #375): the control characters written in it asked
   * nothing by themselves, and its lines go out without the
   * bracketed-paste markers, so that a CLI with bracketed paste on runs
   * the line as it ran the key typed. */
  mappedKey: boolean;
  /** What every line goes out with: the core sends no pasted line without
   * its plan's token, nor before the yes when the plan asks (#116). */
  token: string;
}

/** A line of a paste that holds control characters (the core's
 * `paste::ControlLine`). */
export interface ControlLine {
  /** Which line, from 1, as the text shown counts them. */
  number: number;
  /** Each character once, named, never drawn: `^[ (U+001B)`, `U+202E`. */
  characters: string[];
}

/** A line with control characters as a question names it. */
export interface ShownControlLine extends ControlLine {
  /** In a paste to several sessions, the members whose own text it is
   * in, when the question shows that text apart (a snippet filled for
   * each member); its number then counts that text's lines. Empty for a
   * line of the text the question shows first. */
  sessions: string[];
}

/** The lines that hold control characters in a paste, from each member's
 * own plan (one for a paste into one session), and how many lines hold
 * them. `text` is what the question shows apart for that member, null or
 * absent for the text it shows first (the first member's). Members with
 * the same text count once; the lines of a text shown apart name its
 * members. In line order, a line of the first text before the others of
 * its number. */
export function controlLinesOf(
  plans: {
    name?: string;
    text?: string | null;
    controlLines?: ControlLine[];
    controlLineCount?: number;
  }[],
): { controlLines: ShownControlLine[]; controlLineCount: number } {
  // Each text once: the members it goes to (those with a text of their
  // own) and the first of their plans, which are alike.
  const texts = new Map<
    string | null,
    { plan: (typeof plans)[number]; sessions: string[] }
  >();
  for (const plan of plans) {
    const text = plan.text ?? null;
    const own = text !== null && plan.name !== undefined ? [plan.name] : [];
    const same = texts.get(text);
    if (same) same.sessions.push(...own);
    else texts.set(text, { plan, sessions: own });
  }
  const lines: ShownControlLine[] = [];
  let count = 0;
  for (const { plan, sessions } of texts.values()) {
    count += plan.controlLineCount ?? plan.controlLines?.length ?? 0;
    for (const line of plan.controlLines ?? [])
      lines.push({ ...line, characters: [...line.characters], sessions });
  }
  return {
    controlLines: lines.sort(
      (a, b) => a.number - b.number || a.sessions.length - b.sessions.length,
    ),
    controlLineCount: count,
  };
}

/** A line that runs a command the command guard knows (#120; the core's
 * `guard::GuardHit`). */
export interface GuardHit {
  /** Which line, from 1. */
  number: number;
  /** The line, without its line break. */
  line: string;
  /** The guarded command it matched, as written (`rel[oad]`). */
  command: string;
  /** Where that command comes from: every host's, the host's built-in
   * platform's, or what the workspace's definition adds. */
  source: "everywhere" | "platform" | "workspace";
  /** What the command does, where its name does not say it (#541). */
  note?: string;
}

/** A guarded line as a question names it: in a paste to several sessions,
 * the sessions it goes to. */
export interface GuardedLine extends GuardHit {
  /** Empty for a paste into one session. */
  sessions: string[];
}

/** The guarded lines of a paste to several sessions (each with its own
 * plan's hits), each line once with the sessions it goes to and what it
 * does if any of them says so, in line order. */
export function guardedLines(
  members: { name: string; guarded: GuardHit[] }[],
): GuardedLine[] {
  const lines: GuardedLine[] = [];
  for (const member of members) {
    for (const hit of member.guarded) {
      const same = lines.find(
        (line) => line.number === hit.number && line.line === hit.line,
      );
      if (same) {
        same.sessions.push(member.name);
        same.note ??= hit.note;
      } else lines.push({ ...hit, sessions: [member.name] });
    }
  }
  return lines.sort((a, b) => a.number - b.number);
}

/** For sessions without an inventory host (quick connect). */
export const NO_SAFETY: PasteSafety = {
  environment: null,
  lineDelayMs: 0,
  waitPromptSecs: 0,
  encoding: "utf-8",
};

export const ENVIRONMENT_NAMES: Record<Environment, string> = {
  production: "Production",
  staging: "Staging",
  lab: "Lab",
};

/** How one paste goes out to the multi-send group's members. */
export interface GroupPastePlan {
  /** Each member's own plan, in the order the members were given. */
  members: Omit<PastePlan, "token">[];
  /** Whether the user confirms it once, before any member gets a line. */
  confirm: boolean;
  /** The strictest member environment, for how the question looks. */
  environment: Environment | null;
  /** What every member's lines go out with (#116). */
  token: string;
}

/** How a paste in this window's tab `tab` goes out to the group: each
 * member's session and text. The core plans for the group's members and
 * revision as it has them (a member left out still counts for the
 * question) and takes each session's safety from its own record. */
export async function planGroupPaste(
  tab: number,
  members: { session: number; text: string }[],
  key?: string,
): Promise<GroupPastePlan> {
  await preferencesSaved();
  return invoke<GroupPastePlan>("paste_plan_group", { tab, members, key });
}

/** How one text goes out to several sessions that are not the multi-send
 * group (#119, the sessions a window shows): asked once for all, one token
 * for every session's lines, each session's lines going out as a paste of
 * that session alone. The core takes each session's safety from its own
 * record. */
export async function planSessionsPaste(
  members: { session: number; text: string }[],
): Promise<GroupPastePlan> {
  await preferencesSaved();
  return invoke<GroupPastePlan>("paste_plan_sessions", { members });
}

/** Input the core did not send to a session (#116), and why. */
export interface InputRefused {
  id: number;
  reason: string;
}

/** Calls `refused` with each input the core did not send; resolves to
 * the function that stops listening. */
export function onInputRefused(refused: (input: InputRefused) => void) {
  return listen<InputRefused>("paste-refused", (event) =>
    refused(event.payload),
  );
}

/** The user said yes to the paste of `token`: its lines may go out. */
export function approvePaste(token: string) {
  return invoke<boolean>("paste_approve", { token });
}

/** The paste of `token` is not sent (cancelled). */
export function forgetPaste(token: string) {
  return invoke<void>("paste_forget", { token });
}

/**
 * Stops the paste of `token` in flight (#353): the core sends none of its
 * lines not yet sent, to any session, gives up a line of it waiting for
 * room, and forgets its plan. Every window hears of it (`onPasteStopped`).
 * `typedIn`: the session in whose terminal it was a key that stopped it,
 * which stops every other paste a key there does (#536).
 */
export function stopPasteInCore(token: string, typedIn?: number) {
  return invoke<void>("paste_stop", {
    token,
    ...(typedIn === undefined ? {} : { typedIn }),
  });
}

/**
 * This window is done with the part of the paste `token` for `session`,
 * though not all of it was sent (#536): it must not count as still being
 * sent, or the next key typed would be taken as its Stop.
 */
export function pastePartOver(token: string, session: number) {
  void invoke<void>("paste_part_over", { token, session }).catch(() => {});
}

/** Calls `stopped` with the token of each paste stopped, in any window;
 * resolves to the function that stops listening. */
export function onPasteStopped(stopped: (token: string) => void) {
  return listen<{ token: string }>("paste-stopped", (event) =>
    stopped(event.payload.token),
  );
}

/**
 * Which of the tabs about to join the multi-send group the user confirms
 * first (the core decides: production ones).
 */
export function joinConfirmations(
  joining: { tab: TabId; safety: PasteSafety }[],
): Promise<TabId[]> {
  return invoke<TabId[]>("group_join_check", { joining });
}

/** How `text` is pasted into the session `id` (the core takes its safety
 * from its own record of the host; `safety` is what the window shows).
 * `key`: the chord of the mapped key that pastes `text` (#374, #375); the
 * core plans it as that key's only if the user's keymap maps it to this
 * very text. */
export async function planPaste(
  text: string,
  safety: PasteSafety,
  id: number,
  key?: string,
): Promise<PastePlan> {
  await preferencesSaved();
  return invoke<PastePlan>("paste_plan", { id, text, safety, key });
}

/** How a wait for the prompt after a pasted line ended (the core's words). */
export type LineWait =
  | { kind: "ready" }
  | { kind: "timedOut"; line: number; seconds: number; message: string }
  | { kind: "cancelled" }
  | { kind: "sessionEnded" };

/**
 * A paste to the session `id` begins: the core watches its output so that
 * the prompt after each line is seen. False: the host does not make pastes
 * wait for the prompt (nothing to ask after each line).
 */
export function pasteWaitBegin(id: number): Promise<boolean> {
  return invoke<boolean>("paste_wait_begin", { id });
}

/** Waits after line `line` (from 1, sent as `text`: its echo is not
 * taken for a prompt) until the device shows its prompt, at
 * least the host's line delay, at most its wait for the prompt. */
export function pasteWaitLine(
  id: number,
  line: number,
  text: string,
): Promise<LineWait> {
  return invoke<LineWait>("paste_wait_line", { id, line, text });
}

/** The paste on the session `id` is over: ends a wait in progress. */
export function pasteWaitEnd(id: number): Promise<void> {
  return invoke<void>("paste_wait_end", { id });
}
