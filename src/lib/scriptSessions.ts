// A script job driving the sessions open in the app (#161): the IPC of
// `src-tauri/src/scripts.rs`. The user grants a run its sessions, answers
// the paste's question for what it types (production, the command guard,
// the paste preferences), and sees and takes back what scripts drive. The
// rules are the core's (`script_sessions.rs`); this only carries them.

import { timeOfDay } from "./when";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { GuardHit } from "./paste";
import type { Environment } from "./workspace";

/** A session a grant question offers. */
export interface OfferedSession {
  /** The app's id for the session. */
  session: number;
  /** Its tab's name, and what its header shows. */
  name: string;
  title: string;
  environment: Environment | null;
  /** In the multi-send group now: a script cannot type there while it is. */
  inGroup: boolean;
}

/** To let the run drive some of `sessions`: the user picks which. */
export interface GrantAsk {
  kind: "grant";
  /** The hosts the script named (empty: any of the workspace's). */
  asked: string[];
  sessions: OfferedSession[];
}

/** To type `shown` into the granted session `session`: the paste's
 * question, as a paste of it would ask it. */
export interface SendAsk {
  kind: "send";
  session: number;
  name: string;
  environment: Environment | null;
  /** How many lines. */
  lines: number;
  /** The text as the question shows it. */
  shown: string;
  /** The lines that run a command the command guard knows. */
  guarded: GuardHit[];
  /** `shown` starts with text the script typed before without its Enter
   * (on the device's line already): the command guard and the question
   * look at the whole line. */
  continued: boolean;
}

/** A question from a script run (the core's `ScriptQuestion`). */
export type ScriptQuestion = {
  id: number;
  /** The run asking, and its job's name (the script's path). */
  run: number;
  job: string;
  /** When the run's job started (it tells two runs of a script apart). */
  runStartedMs: number;
  atMs: number;
} & (GrantAsk | SendAsk);

/** A session a run holds (the core's `GrantedSession`). */
export interface GrantedSession {
  session: number;
  name: string;
  host: string | null;
  environment: Environment | null;
  /** Why the grant ended; null while it holds. */
  ended: string | null;
}

/** What one run may drive now. */
export interface RunGrants {
  run: number;
  job: string;
  sessions: GrantedSession[];
}

/** The event the shell sends the main window for each new question. */
export const SCRIPT_QUESTION_EVENT = "script-session-question";
/** The event the shell sends with a question's id when it closed
 * unanswered (its time passed, the script ended, the grant ended). */
export const SCRIPT_QUESTION_CLOSED_EVENT = "script-session-question-closed";
/** The event the shell sends when the grants changed. */
export const SCRIPT_GRANTS_EVENT = "script-sessions-changed";

/** The questions waiting for the user. */
export function scriptQuestions() {
  return invoke<ScriptQuestion[]>("script_session_questions");
}

/** The user's answer to `id`: for a grant, the sessions the run may drive
 * (`allow` false, or none: a no, after which the run asks no more); for a
 * send, whether its lines go. */
export function answerScriptQuestion(
  id: number,
  allow: boolean,
  sessions: number[] = [],
) {
  return invoke<boolean>("script_session_answer", { id, allow, sessions });
}

/** What scripts may drive now, by run. */
export function scriptGrants() {
  return invoke<RunGrants[]>("script_session_grants");
}

/** Takes back what `run` was granted: `session` alone, or all of it. */
export function revokeScriptGrant(run: number, session: number | null = null) {
  return invoke<boolean>("script_session_revoke", { run, session });
}

/** Calls `heard` with each new question; resolves to the function that
 * stops listening. */
export function onScriptQuestion(heard: (question: ScriptQuestion) => void) {
  return getCurrentWebviewWindow().listen<ScriptQuestion>(
    SCRIPT_QUESTION_EVENT,
    (event) => heard(event.payload),
  );
}

/** Calls `closed` with the id of each question that closed unanswered. */
export function onScriptQuestionClosed(closed: (id: number) => void) {
  return getCurrentWebviewWindow().listen<number>(
    SCRIPT_QUESTION_CLOSED_EVENT,
    (event) => closed(event.payload),
  );
}

/** Calls `changed` whenever the grants change. */
export function onScriptGrantsChanged(changed: () => void) {
  return listen(SCRIPT_GRANTS_EVENT, () => changed());
}

/** When the run asking `question` started, for the user: `run started
 * 9:05:07 AM`. */
export function runStartedText(question: ScriptQuestion): string {
  return `run started ${timeOfDay(new Date(question.runStartedMs))}`;
}

/** What the run asked for, for the user: `r1 and r2`, or any session. */
export function askedText(asked: string[]): string {
  if (asked.length === 0) return "any open session of the workspace";
  if (asked.length === 1) return `the open sessions of ${asked[0]}`;
  return `the open sessions of ${asked.slice(0, -1).join(", ")} and ${asked[asked.length - 1]}`;
}
