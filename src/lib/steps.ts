// A snippet's steps on the open session (#23), as the core runs them
// (`enodix_core::steps`): what they will do, for the user to check, then
// the run's progress until it ends.

import { Channel, invoke } from "@tauri-apps/api/core";
import type { GuardHit } from "./paste";
import { preferencesSaved } from "./preferences.svelte";
import type { Recorded } from "./recordedSnippets";
import type { Environment, SnippetSteps } from "./workspace";
import type { WorkspaceRoot } from "./madeFor";

/** What the steps of a snippet will do on a session, or what to ask. */
export type StepsPreview =
  | {
      kind: "ready";
      /** One line each: the answers and stops, then each step. */
      preview: string[];
      count: number;
      /** Whether the user confirms them first (always on production; and
       * when a line runs a command the command guard knows, #120). */
      confirm: boolean;
      /** The lines sent that run a command the command guard knows. */
      guarded: GuardHit[];
      environment: Environment | null;
      /** What identifies the steps shown: given back to run them. */
      digest: string;
      /** The characters of its lines the session's encoding cannot hold,
       * by code; empty when none (the core refuses to run them). */
      unencodableShown: string;
    }
  | { kind: "missing"; names: string[] };

/** Who called a run off. */
export type CalledOff = "user" | "input" | "paste";

/** How a run ended. */
export type RunEnd =
  | { kind: "finished" }
  | {
      kind: "stopped";
      step: number;
      line: string | null;
      pattern: string;
      shown: string;
    }
  | {
      kind: "timedOut";
      step: number;
      line: string | null;
      waitingFor: string;
    }
  | { kind: "calledOff"; step: number; line: string | null; by: CalledOff }
  | { kind: "sessionEnded"; step: number; line: string | null }
  | {
      kind: "notKept";
      step: number;
      line: string | null;
      name: string;
      pattern: string;
    }
  | { kind: "refused"; step: number; line: string | null; reason: string };

/** What a run tells while it goes; `ended` is always the last. */
export type RunEvent =
  | { kind: "step"; index: number; count: number; doing: string }
  | { kind: "skipped"; index: number; count: number; doing: string }
  | { kind: "kept"; index: number; name: string; value: string }
  | { kind: "answered"; index: number; question: string }
  | { kind: "ended"; end: RunEnd; message: string };

/** What the steps of the snippet `name` of the workspace `workspace` (by its
 * root) will do on the session `id`; refused once another one is open. */
export async function stepsPreview(
  workspace: WorkspaceRoot,
  id: number,
  name: string,
  answers: Record<string, string>,
) {
  await preferencesSaved();
  return invoke<StepsPreview>("steps_preview", {
    workspace,
    id,
    name,
    answers,
  });
}

/**
 * Runs the steps of the snippet `name` on the session `id`, as previewed
 * (`previewed`: the preview's digest; steps that changed since are
 * refused); `confirmed`: the user said yes to the preview (refused
 * otherwise where the preview asks). `workspace` as for the preview.
 */
export async function startSteps(
  workspace: WorkspaceRoot,
  id: number,
  name: string,
  answers: Record<string, string>,
  previewed: string,
  confirmed: boolean,
  onevent: (event: RunEvent) => void,
) {
  const onEvent = new Channel<RunEvent>();
  onEvent.onmessage = onevent;
  await preferencesSaved();
  return invoke<void>("steps_start", {
    workspace,
    id,
    name,
    answers,
    previewed,
    confirmed,
    onEvent,
  });
}

export function stopSteps(id: number) {
  return invoke<boolean>("steps_stop", { id });
}

/**
 * A snippet's steps as plain lines, as the snippets file reads (for
 * previews and the Snippets view): each
 * step with its wait, its condition and the values it keeps (#162).
 */
export function stepsText(steps: SnippetSteps): string {
  const lines: string[] = [];
  for (const answer of steps.answers)
    lines.push(`answer ${answer.when} -> ${answer.send || "(Enter)"}`);
  for (const stop of steps.stops) lines.push(`stop at ${stop}`);
  for (const step of steps.steps) {
    const wait =
      step.wait.kind === "prompt"
        ? step.send === null
          ? "wait for the prompt"
          : ""
        : step.wait.kind === "nothing"
          ? "(no wait)"
          : `wait for ${step.wait.pattern}`;
    const condition = step.condition
      ? `${step.condition.kind} ${step.condition.pattern}`
      : "";
    const kept = (step.capture ?? []).map(
      (capture) => `keep {{${capture.name}}} from ${capture.pattern}`,
    );
    lines.push(
      [step.send ?? "", wait, condition, ...kept]
        .filter((part) => part)
        .join("  "),
    );
  }
  return lines.join("\n");
}

/** The first line a snippet's steps send, for the Snippets view's rows. */
export function firstSent(steps: SnippetSteps): string {
  return steps.steps.find((step) => step.send !== null)?.send ?? "";
}

/** Where in a snippet's steps a problem is, as the core tells it (#162). */
export type StepField =
  | { kind: "steps" }
  | { kind: "snippetTimeout" }
  | { kind: "send" | "wait" | "timeout" | "condition"; step: number }
  | { kind: "capture" | "captureName"; step: number; index: number }
  | { kind: "answerWhen" | "answerSend" | "stop"; index: number };

export interface StepProblem {
  field: StepField;
  message: string;
}

/**
 * What is wrong with steps being written, field by field: the core's own
 * check (`steps_check`), the same that refuses to save them. Empty: they
 * can be saved.
 */
export function checkSteps(steps: SnippetSteps) {
  return invoke<StepProblem[]>("steps_check", { steps });
}

/** What names a field in the markers and the problems shown beside it:
 * `send:0`, `capture:1:0`, `stop:2`, `steps`. */
export function fieldKey(field: StepField): string {
  const parts: (string | number)[] = [field.kind];
  if ("step" in field) parts.push(field.step);
  if ("index" in field) parts.push(field.index);
  return parts.join(":");
}

/**
 * Starts recording the session `id` (#162): what is typed there, and the
 * prompts the device shows, become steps. Recording only watches: what is
 * sent does not change.
 */
export function recordStart(id: number) {
  return invoke<void>("session_record_start", { id });
}

/** Stops recording the session `id`: the steps recorded and the notes
 * about them (null: it was not being recorded). Nothing is saved. */
export function recordStop(id: number) {
  return invoke<Recorded | null>("session_record_stop", { id });
}

/** Drops the recording of the session `id` and what it held. */
export function recordDiscard(id: number) {
  return invoke<boolean>("session_record_discard", { id });
}
