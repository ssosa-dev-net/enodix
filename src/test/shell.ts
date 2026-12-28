// A stand-in for the app's shell (`src-tauri`) on the other side of the
// IPC, for the interface's tests: the page runs as it does in the app, and
// what it asks of the shell is recorded here, as the shell would receive
// it. A test answers the commands it is about (`answer`); every other
// command is recorded and answered with nothing. Events (`listen`) are
// Tauri's own mocks; `emit` sends one to the page.

import type { Channel } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { CARD_HOLD_MS } from "../lib/cardHold.svelte";

/** One command the page called, with its arguments. */
export interface Call {
  command: string;
  args: Record<string, unknown>;
}

type Answer = (args: Record<string, unknown>) => unknown;

/** A command's answer that the test gives later (`resolve`, `reject`). */
export interface Pending<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(reason: unknown): void;
}

export function pending<T>(): Pending<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

export interface FakeShell {
  /** Every command called so far, oldest first. */
  calls: Call[];
  /** The calls of `command`, oldest first. */
  called(command: string): Call[];
  /** Answers `command` with what `answer` returns (or resolves to, or
   * throws: an error the page sees as the command's refusal). */
  answer(command: string, answer: Answer): void;
  /** Sends the event `event` to the page (every window listening). */
  emit(event: string, payload: unknown): Promise<void>;
}

/**
 * What the shell answers by itself to the commands a page calls on its own
 * (a terminal's highlights, the forwards marker): nothing to show.
 */
const DEFAULTS: Record<string, Answer> = {
  forwards_list: () => [],
  // No program asks for a login (#95).
  credential_agent_questions: () => [],
  // No X11 (#687); a test gives the kind with `answer`.
  session_x11: () => null,
  // No forwards of the user's own (#126); a forward the core takes.
  own_forwards_list: () => ({
    now: { address: "10.0.0.1", port: 22, route: "r" },
    forwards: [],
  }),
  forward_check: () => null,
  // No server for devices (#137); a test gives one with `answer`.
  tftp_status: () => null,
  sftp_status: () => null,
  ftp_status: () => null,
  // An agent holding no keys (#122); a test gives its keys with `answer`.
  agent_keys: () => [],
  highlight_lines: (args) => (args.lines as string[]).map(() => []),
};

/** Puts a shell in place for this test, in the window `label` (`main`, or
 * `session-<n>` for a session window). */
export function fakeShell(label = "main"): FakeShell {
  const calls: Call[] = [];
  const answers = new Map<string, Answer>();
  mockWindows(label);
  mockIPC(
    (command, args) => {
      const given = (args ?? {}) as Record<string, unknown>;
      calls.push({ command, args: given });
      return (answers.get(command) ?? DEFAULTS[command])?.(given);
    },
    { shouldMockEvents: true },
  );
  return {
    calls,
    called: (command) => calls.filter((call) => call.command === command),
    answer: (command, answer) => void answers.set(command, answer),
    emit: (event, payload) => emit(event, payload),
  };
}

/** The channels a session's events go to, as `session_open` gets them. */
export interface SessionChannels {
  onOutput: Channel<ArrayBuffer>;
  onState: Channel<unknown>;
  onPrompt: Channel<unknown>;
  onHostKey: Channel<unknown>;
  onAgentForwarding: Channel<unknown>;
  onX11Forwarding: Channel<unknown>;
  onRemoteForward: Channel<unknown>;
  onAlgorithms: Channel<unknown>;
  onLogFailure: Channel<unknown>;
  onBackup: Channel<unknown>;
}

/** What the shell sends on a session's channels, as the shell does. */
export function sessionEvents(channels: SessionChannels) {
  const encoder = new TextEncoder();
  return {
    /** Output from the device: raw bytes on the output channel. */
    output(text: string) {
      channels.onOutput.onmessage(encoder.encode(text).buffer as ArrayBuffer);
    },
    connected() {
      channels.onState.onmessage({ state: "connected" });
    },
    /** A connection's first state. */
    connecting() {
      channels.onState.onmessage({ state: "connecting" });
    },
    /** Still connecting, waiting for `waiting`, or no longer waiting
     * (`null`) (#413). */
    waiting(waiting: string | null) {
      channels.onState.onmessage({ state: "connecting", waiting });
    },
    /** What each connection agreed on (`NegotiatedAlgorithms`), sent just
     * before `connected`. */
    algorithms(algorithms: unknown[]) {
      channels.onAlgorithms.onmessage(algorithms);
    },
    /** Where the backup on login stands (`LoginBackupOutcome`). */
    backup(outcome: unknown) {
      channels.onBackup.onmessage(outcome);
    },
    /** The server's login questions (`LoginPrompt`, with its `id`). */
    prompt(prompt: unknown) {
      channels.onPrompt.onmessage(prompt);
    },
    /** A host key to decide on (`HostKeyQuestion`, with its `id`). */
    hostKey(question: unknown) {
      channels.onHostKey.onmessage(question);
    },
    /** Whether to forward the agent (`AgentForwardingQuestion`, with its
     * `id`). */
    agentForwarding(question: unknown) {
      channels.onAgentForwarding.onmessage(question);
    },
    /** Whether to forward X11 (`X11Question`, with its `id`). */
    x11Forwarding(question: unknown) {
      channels.onX11Forwarding.onmessage(question);
    },
    /** Whether to open a remote forward (`RemoteForwardQuestion`, with its
     * `id`). */
    remoteForward(question: unknown) {
      channels.onRemoteForward.onmessage(question);
    },
    /** The connection was lost, and the core plans to try again. */
    lost(retry: { seconds: number; attempt: number; of: number }) {
      channels.onState.onmessage({
        state: "closed",
        reason: "the connection was lost",
        offersPasswordLogin: false,
        negotiation: null,
        retry,
      });
    },
    closed(reason = "the connection closed", offersPasswordLogin = false) {
      channels.onState.onmessage({
        state: "closed",
        reason,
        offersPasswordLogin,
        negotiation: null,
      });
    },
  };
}

/** The bytes of a `session_input` or `session_write` call, as text. */
export function sentText(call: Call): string {
  return new TextDecoder().decode(Uint8Array.from(call.args.data as number[]));
}

/** What `session_open` answers for a session `id` that opened. */
export function opened(id: number) {
  return {
    id,
    consumer: 1,
    encrypted: true,
    agentForwarded: false,
    transport: "ssh",
    record: {
      name: "edge-1",
      title: "admin@edge-1",
      address: null,
      jumpHost: null,
      host: null,
      workspace: null,
      safety: {
        environment: null,
        lineDelayMs: 0,
        waitPromptSecs: 0,
        encoding: "utf-8",
      },
      role: null,
      insecure: null,
    },
  };
}

/** Waits until a question card shown just now takes answers (#350: it
 * takes none for `CARD_HOLD_MS` after it appears), then lets the page
 * catch up. */
export async function pastCardHold() {
  // The card's hold starts when it mounts, which may be after this is
  // called: wait for the cards on the page to say they are no longer held,
  // not for a fixed time.
  await settle();
  const giveUp = performance.now() + 10 * CARD_HOLD_MS;
  const card =
    "[data-host-key], [data-agent-question], [data-x11-question], [data-remote-question], [data-transfer-question]";
  while (
    !document.querySelector(card) ||
    document.querySelector("[data-card-held]")
  ) {
    if (performance.now() > giveUp)
      throw new Error("a question card stayed held");
    await new Promise<void>((resolve) => setTimeout(resolve, 10));
  }
  await settle();
}

/** Lets everything already queued run: promises, then a macrotask. */
export async function settle() {
  for (let round = 0; round < 3; round += 1)
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
}
