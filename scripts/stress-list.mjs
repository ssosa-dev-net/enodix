// The list of tests that fail under load (#255): what `npm run stress` reads
// from a run's report (JUnit, as cargo-nextest writes it), keeps from one
// night to the next, and prints. Without side effects: `scripts/stress.mjs`
// runs the tests.

/** How long a night stays on the list, in days. */
export const KEPT_DAYS = 30;

const ENTITIES = { lt: "<", gt: ">", quot: '"', apos: "'", amp: "&" };

/** What `text` says in an XML attribute or element. */
function unescaped(text) {
  return text.replace(
    /&(?:#x([0-9a-f]+)|#(\d+)|(\w+));/gi,
    (all, x, n, name) =>
      x || n
        ? String.fromCodePoint(x ? parseInt(x, 16) : Number(n))
        : (ENTITIES[name] ?? all),
  );
}

const attribute = (tag, name) =>
  unescaped(tag.match(new RegExp(`\\s${name}="([^"]*)"`))?.[1] ?? "");

/**
 * What a failure says: the panic's own words, without the thread and the
 * line it is at (they change), or how the test ended if it said nothing.
 */
function said(tag, body) {
  const lines = unescaped(body)
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("note: run with"));
  const panic = lines.findIndex((line) => line.includes("panicked at"));
  const words = panic < 0 ? undefined : lines[panic + 1];
  return (words ?? (attribute(tag, "type") || "failed")).slice(0, 200);
}

/**
 * The tests that failed in a report: by name (`<binary> <test>`), how often,
 * and what each said the first time.
 */
export function failuresIn(report) {
  const failed = {};
  let binary = "";
  const parts =
    /<testsuite\s([^>]*)>|<testcase(\s[^>]*[^/])>([\s\S]*?)<\/testcase>/g;
  for (const [, suite, test, inside] of report.matchAll(parts)) {
    if (suite !== undefined) {
      // One suite a round: `enodix-core::jobs@stress-0`.
      binary = attribute(` ${suite}`, "name").replace(/@stress-\d+$/, "");
      continue;
    }
    const failure = inside.match(
      /<(?:failure|error)(\s[^>]*?)?(?:\/>|>([\s\S]*?)<\/(?:failure|error)>)/,
    );
    if (!failure) continue;
    const name = `${binary} ${attribute(test, "name")}`;
    failed[name] ??= {
      times: 0,
      said: said(failure[1] ?? "", failure[2] ?? ""),
    };
    failed[name].times += 1;
  }
  return failed;
}

/** `nights` and tonight's, without those older than `KEPT_DAYS`. */
export function withTonight(nights, tonight) {
  const oldest = Date.parse(tonight.at) - KEPT_DAYS * 24 * 60 * 60 * 1000;
  return [...nights.filter((night) => Date.parse(night.at) >= oldest), tonight];
}

/**
 * The list, the worst first: each test that failed in `nights` (the last is
 * tonight), how often tonight and in all of them, and what it said last.
 */
export function listOf(nights) {
  const tonight = nights.at(-1);
  const tests = new Map();
  for (const night of nights) {
    for (const [name, { times, said }] of Object.entries(night.failed)) {
      const test = tests.get(name) ?? { name, times: 0 };
      tests.set(name, {
        name,
        times: test.times + times,
        said,
        last: night.at,
      });
    }
  }
  return [...tests.values()]
    .map((test) => ({
      ...test,
      tonight: tonight.failed[test.name]?.times ?? 0,
    }))
    .sort(
      (a, b) =>
        b.times - a.times ||
        b.tonight - a.tonight ||
        a.name.localeCompare(b.name),
    );
}

/** The tests that failed tonight, and not for the first time. */
export const again = (list) =>
  list.filter((test) => test.tonight > 0 && test.times > 1);

/** The list as Markdown, for the run's summary. */
export function markdown(nights, system) {
  const tonight = nights.at(-1);
  const rounds = nights.reduce((sum, night) => sum + night.rounds, 0);
  const list = listOf(nights);
  const title = `### Tests under load (${system})`;
  const of = `rounds in this run: ${tonight.rounds}, in all ${nights.length} kept: ${rounds}`;
  if (list.length === 0) return `${title}\n\nNone failed (${of}).\n`;
  const cell = (text) =>
    text.replaceAll("|", "\\|").replaceAll("<", "&lt;").replaceAll("\n", " ");
  const rows = list.map(
    (test) =>
      `| ${cell(test.name)} | ${test.tonight} | ${test.times} | ${test.last.slice(0, 10)} | ${cell(test.said)} |`,
  );
  return [
    title,
    "",
    `The worst first (${of}).`,
    "",
    "| Test | This run | In all | Last | What it said |",
    "| --- | --- | --- | --- | --- |",
    ...rows,
    "",
  ].join("\n");
}
