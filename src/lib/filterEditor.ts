// The filter editor's form, and the condition it makes. The core is the
// judge of a pattern (a bad regular expression or prefix comes back from
// saving with its reason, shown in the dialog); this only turns the form
// into a condition and refuses what is plainly incomplete.

import type { Condition, MatchKind } from "./workspace";

/** How a condition compares, as the editor offers it. */
export const FILTER_MATCHES: { value: MatchKind; label: string }[] = [
  { value: "glob", label: "Equals (* for any text)" },
  { value: "regex", label: "Regular expression" },
  { value: "cidr", label: "Address prefix (CIDR)" },
  { value: "range", label: "Address range (first-last)" },
];

/**
 * The condition of the editor's `values` (`field`, `match`, `value` with
 * one alternative per line, `negate` "true" or "false"), or why there is
 * none. The first line is the value and the rest are alternatives; the
 * options at their defaults are left out.
 */
export function filterCondition(
  values: Record<string, string>,
): { condition: Condition } | { error: string } {
  const field = values.field;
  const kind = (values.match || "glob") as MatchKind;
  const lines = (values.value ?? "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "");
  if (!values["filter-name"]?.trim())
    return { error: "Give the filter a name." };
  if (lines.length === 0) return { error: "Enter a value to compare with." };
  if ((kind === "cidr" || kind === "range") && field !== "address") {
    return {
      error:
        "An address prefix or range applies to the management address: choose that field.",
    };
  }
  if (field === "text" && kind !== "glob") {
    return {
      error: "Any field is searched as words: compare it as equals.",
    };
  }
  const condition: Condition = { field, value: lines[0] };
  if (lines.length > 1) condition.alternatives = lines.slice(1);
  if (values.negate === "true") condition.negate = true;
  if (kind !== "glob") condition.kind = kind;
  return { condition };
}
