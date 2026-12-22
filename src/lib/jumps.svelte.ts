// The logged-in connections to jump hosts that sessions, Files tabs, jobs
// and tunnels share (#125). The core keeps them and decides everything;
// this keeps every window's view of them (asked again whenever the shell
// says they changed, `shared-jumps-changed`), which of them each session
// goes over, and carries "Log in now" of a job's pre-flight.

import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { HostKeyDecision, HostKeyQuestion, LoginPrompt } from "./session";

/** A shared connection as something goes over it. */
export interface SharedJumpUse {
  /** The jump host's id in the workspace. */
  jumpHost: string;
  /** Who it is logged in as. */
  user: string;
  /** When it was logged in to, in milliseconds since 1970. */
  since: number;
}

/** A shared connection as the core keeps it. */
export interface SharedJump extends SharedJumpUse {
  id: number;
  /** What goes over it now: tabs and tunnels, and jobs. */
  sessions: number;
  jobs: number;
  /** Nothing new goes over it: it ends with what uses it. */
  closing: boolean;
}

/** What closing the shared connections ends. */
export interface SharedJumpsInUse {
  connections: number;
  sessions: number;
  jobs: number;
}

/** Offered in Preferences, as the core limits it (60 minutes at most). */
export const GRACE_MINUTES = [0, 1, 5, 10, 30, 60];

/** The shared connections, in every window. */
export const sharedJumps = $state<{ list: SharedJump[] }>({ list: [] });

/** The shared connections each session goes over, by session id. A session
 * can be told of before its page knows its id, so all are kept. */
const sessionJumps = $state<Record<number, SharedJumpUse[]>>({});

let started: Promise<void> | null = null;

async function reload() {
  try {
    sharedJumps.list =
      (await invoke<SharedJump[] | null>("shared_jumps_list")) ?? [];
  } catch {
    // Kept as it was: the next change asks again.
  }
}

/** Follows the shared connections; once per window. */
export function followSharedJumps(): Promise<void> {
  started ??= (async () => {
    await listen("shared-jumps-changed", () => void reload());
    await reload();
  })();
  return started;
}

/** The terminals of this window that follow them, and their listener. */
let followers = 0;
let followed: Promise<UnlistenFn> | null = null;

/** Follows which shared connections the sessions go over, as long as a
 * terminal is there; returns how it stops. */
export function followSessionJumps(): () => void {
  followers += 1;
  followed ??= listen<{ id: number; jumps: SharedJumpUse[] }>(
    "session-shared-jumps",
    ({ payload }) => {
      sessionJumps[payload.id] = payload.jumps;
    },
  );
  return () => {
    followers -= 1;
    if (followers > 0) return;
    followed?.then((stop) => stop()).catch(() => {});
    followed = null;
  };
}

/**
 * Resolves once they are followed. Waited for before a session is opened:
 * over a connection that is there already, it is told of before the shell
 * has answered with its id.
 */
export async function sessionJumpsFollowed(): Promise<void> {
  // Without it the header says nothing of it; the session opens all the
  // same.
  await followed?.catch(() => {});
}

/** The shared connections the session `id` goes over; none: its own. */
export function jumpsOfSession(id: number): SharedJumpUse[] {
  return sessionJumps[id] ?? [];
}

/** Takes over what the window a session comes from knew, unless this one
 * was told since. */
export function adoptSessionJumps(id: number, jumps: SharedJumpUse[]) {
  if (jumps.length > 0) sessionJumps[id] ??= jumps;
}

/** The session `id` connects anew, or is gone. */
export function forgetSessionJumps(id: number) {
  delete sessionJumps[id];
}

/** What closing them would end now, for the question asked first. */
export function sharedJumpsInUse(): Promise<SharedJumpsInUse> {
  return invoke<SharedJumpsInUse>("shared_jumps_in_use");
}

/** "Close shared connections". */
export function closeSharedJumps(): Promise<SharedJumpsInUse> {
  return invoke<SharedJumpsInUse>("shared_jumps_close");
}

/** The question asked before the shared connections are closed, while it is
 * up in this window (`ConfirmCloseJumps`). */
export const closingJumps = $state<{ asked: SharedJumpsInUse | null }>({
  asked: null,
});

/** Asks whether to close them, saying what ends with them. */
export async function askToCloseJumps(): Promise<void> {
  // The list the question shows is read again too.
  const [asked] = await Promise.all([sharedJumpsInUse(), reload()]);
  closingJumps.asked = asked;
}

const clock = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
});

/** `bastion as admin, logged in at 14:05`. */
export function jumpText(jump: SharedJumpUse): string {
  return `${jump.jumpHost} as ${jump.user}, logged in at ${clock.format(jump.since)}`;
}

/** One way through jump hosts of a planned job (`JobRoute` in the core). */
export interface JobRoute {
  /** The jump hosts' ids, in the order they are connected to. */
  jumpHosts: string[];
  /** The connection to the last of them, when one is open. */
  open: SharedJumpUse | null;
  /** The hosts that will run and go this way. */
  hosts: number;
  /** The hosts left out because the way would have to ask. */
  skipped: number;
  /** Logging in now opens the way for the job. */
  canLogIn: boolean;
}

/** What "Log in now" reports. */
export type JumpLoginMessage =
  | { kind: "hostKey"; question: HostKeyQuestion }
  | { kind: "prompt"; prompt: LoginPrompt }
  | { kind: "notice"; text: string }
  /** What it waits for (a touch of the security key, #124), starting in
   * lower case; null once that is over. */
  | { kind: "waiting"; text: string | null }
  /** The last one: planning again counts the hosts behind it. */
  | { kind: "loggedIn" }
  /** The last one; `cancelled`: given up in the window. */
  | { kind: "failed"; reason: string; cancelled: boolean };

/** Logs in to the jump hosts of the way `route` of the kept plan `plan`;
 * resolves to the login's number. */
export function logInForJob(
  plan: number,
  route: number,
  onEvent: (message: JumpLoginMessage) => void,
): Promise<number> {
  return invoke<number>("job_jumps_log_in", {
    plan,
    route,
    onEvent: new Channel<JumpLoginMessage>(onEvent),
  });
}

export function answerJumpLogin(
  login: number,
  question: number,
  answers: string[],
): Promise<void> {
  return invoke("job_jumps_answer", { login, question, answers });
}

export function decideJumpLoginKey(
  login: number,
  question: number,
  decision: HostKeyDecision,
): Promise<void> {
  return invoke("job_jumps_decide_host_key", { login, question, decision });
}

export function cancelJumpLogin(login: number): Promise<void> {
  return invoke("job_jumps_cancel", { login });
}
