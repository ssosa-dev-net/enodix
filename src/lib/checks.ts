// Configuration checks (#710): the workspace's rules for its devices'
// configurations, checked by the core against the newest kept backup of each
// host. Nothing here connects to a device.

import { invoke } from "@tauri-apps/api/core";
import type { BackedUpHost } from "./jobs";
import type { WorkspaceRoot } from "./madeFor";
import { editing, type Edited } from "./workspace";

/** The hosts a rule is for: a folder and below ("": every host), or those a
 * saved filter shows. */
export type CheckScope =
  { kind: "folder"; path: string } | { kind: "filter"; name: string };

/** What a rule asks of some platforms. Each text is a pattern for a line. */
export interface CheckPart {
  platforms: string[];
  /** Checks each block on its own; null: the whole configuration. */
  each: string | null;
  when: string[];
  unless: string[];
  mustHave: string[];
  mustNotHave: string[];
  nothingElse: string[];
}

export interface CheckException {
  host: string;
  reason: string;
}

export interface CheckRule {
  name: string;
  why: string;
  enabled: boolean;
  scope: CheckScope;
  parts: CheckPart[];
  exceptions: CheckException[];
}

/** A rule as the workspace lists it. */
export interface ListedCheck {
  rule: CheckRule;
  /** What it names that is not in the workspace (any more). */
  problem: string | null;
}

export type Outcome = "passed" | "failed" | "notChecked" | "excepted";

export interface Finding {
  message: string;
  /** The line of the backup to look at, from 1; null: all of it lacks it. */
  line: number | null;
}

/** A rule on one host. */
export interface HostResult {
  host: string;
  outcome: Outcome;
  /** Why it was not checked, or is an exception. */
  reason: string | null;
  findings: Finding[];
  /** How many more findings there are. */
  more: number;
  /** It failed since the last backup, which found the configuration changed:
   * the version before it did not. */
  new: boolean;
}

export interface RuleReport {
  rule: string;
  why: string;
  problem: string | null;
  results: HostResult[];
}

export interface CheckReport {
  /** The rules that are on. */
  rules: RuleReport[];
  /** The backup each host was checked by; a host with none is not here. */
  backups: BackedUpHost[];
}

/** Checks the newest backups by the workspace's rules, or by `rules`, which
 * need not be saved. */
export function runChecks(
  workspace: WorkspaceRoot,
  rules: CheckRule[] | null = null,
) {
  return invoke<CheckReport>("checks_run", { workspace, rules });
}

/** Checks again and writes what that found to `path`, as CSV. */
export function exportChecks(workspace: WorkspaceRoot, path: string) {
  return invoke<void>("checks_export", { workspace, path });
}

/** Rules to start a new one from. */
export function exampleRules() {
  return invoke<CheckRule[]>("checks_examples");
}

/** Saves a rule in place of `shown`, the one the form was last shown, or as a
 * new one. */
export function saveCheckRule(
  workspace: WorkspaceRoot,
  shown: CheckRule | null,
  rule: CheckRule,
) {
  return editing<Edited<null>>("check_rule_save", { workspace, shown, rule });
}

export function deleteCheckRule(workspace: WorkspaceRoot, shown: CheckRule) {
  return editing<Edited<null>>("check_rule_delete", { workspace, shown });
}

/** A part as the form holds it: a line of text for each pattern. */
export interface PartDraft {
  platforms: string[];
  each: string;
  when: string;
  unless: string;
  mustHave: string;
  mustNotHave: string;
  nothingElse: string;
}

export interface CheckDraft extends Omit<CheckRule, "parts"> {
  parts: PartDraft[];
}

export const newPart = (): PartDraft => ({
  platforms: [],
  each: "",
  when: "",
  unless: "",
  mustHave: "",
  mustNotHave: "",
  nothingElse: "",
});

export const newRule = (): CheckRule => ({
  name: "",
  why: "",
  enabled: true,
  scope: { kind: "folder", path: "" },
  parts: [
    {
      platforms: [],
      each: null,
      when: [],
      unless: [],
      mustHave: [],
      mustNotHave: [],
      nothingElse: [],
    },
  ],
  exceptions: [],
});

export function draftOf(rule: CheckRule): CheckDraft {
  return {
    ...rule,
    scope: { ...rule.scope },
    exceptions: rule.exceptions.map((exception) => ({ ...exception })),
    parts: rule.parts.map((part) => ({
      platforms: [...part.platforms],
      each: part.each ?? "",
      when: part.when.join("\n"),
      unless: part.unless.join("\n"),
      mustHave: part.mustHave.join("\n"),
      mustNotHave: part.mustNotHave.join("\n"),
      nothingElse: part.nothingElse.join("\n"),
    })),
  };
}

/** The rule the form would save. */
export function ruleOf(draft: CheckDraft): CheckRule {
  const lines = (text: string) =>
    text
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line !== "");
  return {
    name: draft.name.trim(),
    why: draft.why.trim(),
    enabled: draft.enabled,
    scope: { ...draft.scope },
    exceptions: draft.exceptions.map(({ host, reason }) => ({
      host: host.trim(),
      reason: reason.trim(),
    })),
    parts: draft.parts.map((part) => ({
      platforms: [...part.platforms],
      each: part.each.trim() || null,
      when: lines(part.when),
      unless: lines(part.unless),
      mustHave: lines(part.mustHave),
      mustNotHave: lines(part.mustNotHave),
      nothingElse: lines(part.nothingElse),
    })),
  };
}

/** What each text of a part means, in the words of the form. */
export const PART_WORDS = {
  each: "Check each block that starts with",
  when: "Only where there is",
  unless: "But not where there is",
  mustHave: "Must have",
  mustNotHave: "Must not have",
  nothingElse: "Nothing else like",
} as const;

export function scopeText(scope: CheckScope): string {
  if (scope.kind === "filter") return `hosts of the filter ${scope.name}`;
  return scope.path === "" ? "every host" : `hosts in ${scope.path}`;
}

/** What a part asks, a line for each thing it says. */
export function partText(part: CheckPart): string {
  const said = (Object.keys(PART_WORDS) as (keyof typeof PART_WORDS)[]).flatMap(
    (key) => {
      const texts = part[key];
      return (texts === null || typeof texts === "string" ? [texts] : texts)
        .filter((text) => text !== null)
        .map((text) => `${PART_WORDS[key]}: ${text}`);
    },
  );
  return [part.platforms.join(", "), ...said].join("\n");
}
