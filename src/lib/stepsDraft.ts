// A snippet's steps as the editor holds them while they are written (#162):
// every field a string, as typed, so that an empty field is not lost, and a
// key on each row to keep it apart when rows move. The core checks them
// (`steps_check`) as the file would read them, after `toSteps`.

import type { SnippetSteps, StepCondition, StepWait } from "./workspace";

export interface DraftStep {
  key: number;
  /** What the step sends: a line (`send`), just Enter (a blank line, as
   * `[confirm]` and "Press RETURN" need), or nothing (it only waits). */
  sendKind: "line" | "enter" | "nothing";
  /** The line, when `sendKind` is "line". */
  send: string;
  wait: "prompt" | "for" | "nothing";
  /** What `wait: "for"` waits for. */
  waitPattern: string;
  /** Seconds, as typed; empty: the snippet's. */
  timeout: string;
  condition: "" | "if" | "unless";
  conditionPattern: string;
  capture: { key: number; name: string; pattern: string }[];
}

export interface DraftAnswer {
  key: number;
  when: string;
  send: string;
}

export interface DraftStops {
  key: number;
  pattern: string;
}

export interface DraftSteps {
  steps: DraftStep[];
  answers: DraftAnswer[];
  stops: DraftStops[];
  /** Seconds, as typed. */
  timeout: string;
}

let nextKey = 1;
export const newKey = () => nextKey++;

/** A new step: a line to send, then the prompt. */
export function blankStep(send = ""): DraftStep {
  return {
    key: newKey(),
    sendKind: "line",
    send,
    wait: "prompt",
    waitPattern: "",
    timeout: "",
    condition: "",
    conditionPattern: "",
    capture: [],
  };
}

/** The editor's form of steps read from the file. */
export function toDraft(steps: SnippetSteps): DraftSteps {
  return {
    steps: steps.steps.map((step) => ({
      key: newKey(),
      sendKind:
        step.send === null ? "nothing" : step.send === "" ? "enter" : "line",
      send: step.send ?? "",
      wait: step.wait.kind,
      waitPattern: step.wait.kind === "for" ? step.wait.pattern : "",
      timeout: step.timeoutSecs === null ? "" : String(step.timeoutSecs),
      condition: step.condition?.kind ?? "",
      conditionPattern: step.condition?.pattern ?? "",
      capture: (step.capture ?? []).map((capture) => ({
        key: newKey(),
        ...capture,
      })),
    })),
    answers: steps.answers.map((answer) => ({ key: newKey(), ...answer })),
    stops: steps.stops.map((pattern) => ({ key: newKey(), pattern })),
    timeout: String(steps.timeoutSecs),
  };
}

const MAX_SECONDS = 4294967295;

/** A number typed in a timeout field: 0 when it is not one, and at most
 * what the core holds (u32); the core refuses either as out of bounds. */
function seconds(text: string): number {
  const trimmed = text.trim();
  return /^\d+$/.test(trimmed) ? Math.min(Number(trimmed), MAX_SECONDS) : 0;
}

/** The steps as the snippets file holds them, from what was typed. */
export function toSteps(draft: DraftSteps): SnippetSteps {
  return {
    steps: draft.steps.map((step) => {
      const wait: StepWait =
        step.wait === "for"
          ? { kind: "for", pattern: step.waitPattern }
          : { kind: step.wait };
      const condition: StepCondition | null =
        step.condition === ""
          ? null
          : { kind: step.condition, pattern: step.conditionPattern };
      return {
        // A line left empty sends nothing: only "just Enter" sends a blank
        // line, so what was read is written back as it was.
        send:
          step.sendKind === "enter"
            ? ""
            : step.sendKind === "line" && step.send !== ""
              ? step.send
              : null,
        wait,
        timeoutSecs: step.timeout.trim() === "" ? null : seconds(step.timeout),
        condition,
        capture: step.capture.map(({ name, pattern }) => ({ name, pattern })),
      };
    }),
    answers: draft.answers.map(({ when, send }) => ({ when, send })),
    stops: draft.stops.map((stop) => stop.pattern),
    timeoutSecs: seconds(draft.timeout),
  };
}

/** Plain text as steps: each line sent in turn, waiting for the prompt; a
 * blank line is a step that sends just Enter (blank lines at the end of the
 * text are left out). */
export function fromText(text: string): DraftSteps {
  const lines = text.split(/\r\n|\n|\r/);
  while (lines.length > 0 && lines[lines.length - 1].trim() === "") lines.pop();
  return {
    steps:
      lines.length === 0
        ? [blankStep()]
        : lines.map((line) => {
            const step = blankStep(line);
            if (line.trim() === "") {
              step.sendKind = "enter";
              step.send = "";
            }
            return step;
          }),
    answers: [],
    stops: [],
    timeout: "30",
  };
}

/** Moves the item at `from` to `to` (both in range), in place. */
export function move<T>(list: T[], from: number, to: number) {
  if (to < 0 || to >= list.length || from === to) return;
  const [item] = list.splice(from, 1);
  list.splice(to, 0, item);
}
