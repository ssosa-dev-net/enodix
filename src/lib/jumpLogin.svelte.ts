// "Log in now" of a job's pre-flight (#125): one login at a time to the jump
// hosts of one of the plan's ways, from the button to its last message. Its
// line shows in `JobRoutes`, its questions in `JumpLoginCards`.

import {
  answerJumpLogin,
  cancelJumpLogin,
  decideJumpLoginKey,
  logInForJob,
  type JumpLoginMessage,
} from "./jumps.svelte";
import { saidToo } from "./notices";
import type { HostKeyDecision, HostKeyQuestion, LoginPrompt } from "./session";

export class JumpLogin {
  /** The jump host being logged in to; null: none. */
  name = $state<string | null>(null);
  /** The login's number; its events can come before it does. */
  id = $state<number | null>(null);
  hostKey = $state<HostKeyQuestion | null>(null);
  prompt = $state<LoginPrompt | null>(null);
  notice = $state<string | null>(null);
  /** What it waits for now: a touch of the security key (#124). */
  waitsFor = $state<string | null>(null);
  failure = $state<string | null>(null);
  /** Counts the logins: what an earlier one still says is dropped. */
  #current = 0;
  #onLoggedIn: () => void;

  /** `onLoggedIn`: the plan is made again. */
  constructor(onLoggedIn: () => void) {
    this.#onLoggedIn = onLoggedIn;
  }

  async logIn(plan: number, route: number, name: string) {
    const mine = ++this.#current;
    this.#over();
    this.failure = null;
    this.name = name;
    try {
      const id = await logInForJob(plan, route, (message) => {
        if (mine === this.#current) this.#heard(name, message);
      });
      // Given up, or the tab was closed, before its number was known.
      if (mine !== this.#current) void cancelJumpLogin(id).catch(() => {});
      else if (this.name !== null) this.id = id;
    } catch (error) {
      if (mine !== this.#current) return;
      this.#over();
      this.failure = `Could not log in to ${name}: ${error}`;
    }
  }

  giveUp() {
    const id = this.id;
    this.#current++;
    this.#over();
    if (id !== null) void cancelJumpLogin(id).catch(() => {});
  }

  answer(answers: string[]) {
    const { id, prompt } = this;
    if (id === null || prompt === null) return;
    this.prompt = null;
    void answerJumpLogin(id, prompt.id, answers).catch(() => {});
  }

  decide(decision: HostKeyDecision) {
    const { id, hostKey } = this;
    if (id === null || hostKey === null) return;
    this.hostKey = null;
    void decideJumpLoginKey(id, hostKey.id, decision).catch(() => {});
  }

  #over() {
    this.name = null;
    this.id = null;
    this.hostKey = null;
    this.prompt = null;
    this.notice = null;
    this.waitsFor = null;
  }

  #heard(name: string, message: JumpLoginMessage) {
    if (message.kind === "hostKey") {
      this.prompt = null;
      this.hostKey = message.question;
    } else if (message.kind === "prompt") {
      this.hostKey = null;
      this.prompt = message.prompt;
    } else if (message.kind === "notice") {
      this.notice = saidToo(this.notice, message.text);
    } else if (message.kind === "waiting") {
      this.waitsFor = message.text;
    } else if (message.kind === "loggedIn") {
      this.#over();
      this.#onLoggedIn();
    } else {
      this.#over();
      if (!message.cancelled)
        this.failure = `Could not log in to ${name}: ${message.reason}`;
    }
  }
}
