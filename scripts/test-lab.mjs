// The containerlab device suite, and the result file of its run (#491).
//
//   npm run test:lab                  every check
//   npm run test:lab -- lab_files     one of them (a test's name)
//
// It fails without a lab file, when a check failed, and when one ran on no
// device and the lab file does not name it in `left_out`. The result file
// (lab/results/, not in git) says which commit was checked, when, on which
// devices at which versions, and what became of each check. It goes on the
// release's ticket: docs/dev/releasing.md, "The release gate".
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// What the suite wrote down (crates/core/tests/lab/record.rs): the devices
// with their versions, and what became of each check. A check that began and
// did not end has failed; one that never began was not run.
export function readRecord(text) {
  const devices = new Map();
  const checks = new Map();
  let nodes = [];
  const lines = text
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  for (const line of lines) {
    if (line.started) {
      for (const name of line.checks)
        if (!checks.has(name)) checks.set(name, { name, result: "not run" });
      for (const device of line.devices)
        devices.set(device.name, { ...devices.get(device.name), ...device });
      nodes = line.nodes;
      checks.set(line.started, { name: line.started, result: "failed" });
    } else if (line.left_out) {
      const name = line.left_out;
      checks.set(name, { name, result: "left out", why: line.why });
    } else if (line.check) {
      const name = line.check;
      const having = (result) =>
        line.findings.filter((finding) => finding.result === result);
      const result = having("failed").length
        ? "failed"
        : having("passed").length
          ? "passed"
          : "not checked";
      checks.set(name, { name, result, findings: line.findings });
    } else if (line.device) {
      devices.get(line.device).version = line.version;
    }
  }
  return {
    devices: [...devices.values()],
    nodes,
    checks: [...checks.values()],
  };
}

// Whether the run passed: every check of a whole run passed or was left out
// on purpose. `partial`: only some were asked for, so the others may be
// missing. `suitePassed`: how cargo ended.
export function passed({ checks }, { partial, suitePassed }) {
  const good = ["passed", "left out", ...(partial ? ["not run"] : [])];
  return (
    suitePassed &&
    checks.some((check) => check.result === "passed") &&
    checks.every((check) => good.includes(check.result))
  );
}

const cell = (text) => String(text).replaceAll("|", "\\|").replace(/\s+/g, " ");

function table(head, rows) {
  const line = (cells) => `| ${cells.map(cell).join(" | ")} |`;
  return [line(head), line(head.map(() => "---")), ...rows.map(line)].join(
    "\n",
  );
}

const where = (findings, result) => {
  const on = (findings ?? [])
    .filter((finding) => finding.result === result)
    .map((finding) => finding.on ?? "no one device");
  return [...new Set(on)].join(", ");
};

// Why a check was not made, each reason with its devices.
function reasons({ why, findings = [] }) {
  if (why) return why;
  const devices = new Map();
  for (const finding of findings)
    if (finding.why)
      devices.set(finding.why, [
        ...(devices.get(finding.why) ?? []),
        ...(finding.on ? [finding.on] : []),
      ]);
  return [...devices]
    .map(([reason, on]) => (on.length ? `${on.join(", ")}: ${reason}` : reason))
    .join("; ");
}

export function report(record, run) {
  const { commit, changed, date, partial } = run;
  const good = passed(record, run);
  const notes = [];
  if (changed)
    notes.push(
      "The working tree had changes that are not in this commit, so this is no evidence for a release.",
    );
  if (partial)
    notes.push(
      "Only some of the checks were asked for, so this is no evidence for a release.",
    );
  return `# Containerlab device suite: ${good ? "passed" : "FAILED"}

- Commit: ${commit}${changed ? " (with changes)" : ""}
- Date: ${date}
${notes.map((note) => `- ${note}\n`).join("")}
## Devices

${table(
  ["Device", "Platform", "Version"],
  record.devices.map(({ name, platform, version, second_login }) => [
    name,
    platform,
    version ?? (second_login ? "(a second login)" : "not read"),
  ]),
)}
${record.nodes.length ? `\nNodes for one login check each: ${record.nodes.join(", ")}.\n` : ""}
## Checks

${table(
  ["Check", "Result", "Passed on", "Failed on", "Not checked"],
  record.checks.map((check) => [
    check.name,
    check.result === "failed" ? "FAILED" : check.result,
    where(check.findings, "passed"),
    where(check.findings, "failed"),
    reasons(check),
  ]),
)}
`;
}

function main(names) {
  const say = (text) => console.error(`test:lab: ${text}`);
  const lab = process.env.ENODIX_LAB_CONFIG?.trim();
  if (!lab && !existsSync(join(ROOT, "lab", "lab.yaml"))) {
    say(
      "no lab configured, so nothing was checked. Set ENODIX_LAB_CONFIG to a lab file, " +
        "or make lab/lab.yaml from lab/lab.example.yaml (docs/dev/containerlab.md).",
    );
    return 1;
  }
  const git = (...args) => {
    const done = spawnSync("git", args, { cwd: ROOT, encoding: "utf8" });
    if (done.status !== 0)
      throw new Error(`git ${args.join(" ")} failed: ${done.stderr ?? ""}`);
    return done.stdout.trim();
  };
  const commit = git("rev-parse", "HEAD");
  const changed = git("status", "--porcelain") !== "";
  const date = new Date().toISOString().slice(0, 16).replace("T", " ") + " UTC";

  const temp = mkdtempSync(join(tmpdir(), "enodix-lab-"));
  const written = join(temp, "record");
  const cargo = (...args) =>
    spawnSync("cargo", args, {
      cwd: ROOT,
      stdio: "inherit",
      env: { ...process.env, ENODIX_LAB_RECORD: written },
    }).status === 0;
  try {
    if (!cargo("build", "-p", "enodix-cli")) return 1;
    const suitePassed = cargo(
      ...["test", "-p", "enodix-core", "--test", "containerlab", "--"],
      ...["--ignored", "--nocapture", "--test-threads=1", ...names],
    );
    if (!existsSync(written)) {
      say("no check ran, so there is no result file.");
      return 1;
    }
    const record = readRecord(readFileSync(written, "utf8"));
    const run = {
      commit,
      changed,
      date,
      partial: names.length > 0,
      suitePassed,
    };
    const folder = join(ROOT, "lab", "results");
    mkdirSync(folder, { recursive: true });
    const stamp = date.slice(0, 16).replace(" ", "-").replace(":", "");
    const file = join(folder, `lab-${stamp}-${commit.slice(0, 8)}.md`);
    writeFileSync(file, report(record, run));
    const good = passed(record, run);
    say(`${good ? "passed" : "FAILED"}. The result file: ${file}`);
    return good ? 0 : 1;
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

// The real path: import.meta.url has links resolved, and a clone reached
// through one must not end here having checked nothing.
if (
  process.argv[1] &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
)
  process.exit(main(process.argv.slice(2)));
