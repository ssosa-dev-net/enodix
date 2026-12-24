// Repeats the Rust tests beside a running build (#255), and lists the ones
// that failed, the worst first: tests that depend on how fast the computer is
// fail there long before they fail in a pull request.
//
//   npm run stress                              every test, five times
//   npm run stress -- --rounds 50 serial_jobs   the tests with that in their name
//   npm run stress -- --rounds 50 -E 'binary(serial_jobs)'
//
// What is not an option of this script goes to `cargo nextest run`.
//
//   --rounds <n>     how often each test runs (5)
//   --keep <file>    the list from one run to the next (JSON): this run is
//                    added, and what is older than a month dropped
//   --no-load        without the build beside them
//
// It exits with 1 when a test failed that had failed before, in this run or in
// one kept in the file: a test that failed once is listed, and no more. There
// are no retries here or anywhere (.config/nextest.toml).

import { spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  again,
  failuresIn,
  listOf,
  markdown,
  withTonight,
} from "./stress-list.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
/** The profile `stress` of .config/nextest.toml writes it. */
const REPORT = join(ROOT, "target", "nextest", "stress", "junit.xml");
/** The build beside the tests has a folder of its own, or they would wait for
 * each other. */
const LOAD = join(ROOT, "target", "stress-load");

function fail(message) {
  console.error(`stress: ${message}`);
  process.exit(1);
}

function options(args) {
  const chosen = { rounds: 5, keep: undefined, load: true, tests: [] };
  for (let at = 0; at < args.length; at += 1) {
    if (args[at] === "--rounds") {
      at += 1;
      chosen.rounds = Number(args[at]);
      if (!Number.isInteger(chosen.rounds) || chosen.rounds < 1)
        fail("--rounds takes a whole number");
    } else if (args[at] === "--keep") {
      at += 1;
      chosen.keep = args[at] ?? fail("--keep takes a file");
    } else if (args[at] === "--no-load") {
      chosen.load = false;
    } else {
      chosen.tests.push(args[at]);
    }
  }
  return chosen;
}

function cargo(args) {
  const done = spawnSync("cargo", args, { cwd: ROOT, stdio: "inherit" });
  if (done.error) fail(`cannot run cargo: ${done.error.message}`);
  return done.status;
}

/** Builds the core again and again; the answer stops it. */
function load() {
  let stopped = false;
  let running;
  const next = (args, then) => {
    if (stopped) return;
    running = spawn("cargo", [...args, "--target-dir", LOAD], {
      cwd: ROOT,
      stdio: "ignore",
      // A group of its own, to end the compilers with it.
      detached: process.platform !== "win32",
    });
    running.on("error", () => {});
    running.on("exit", then);
  };
  const build = () => next(["build", "-p", "enodix-core"], clean);
  const clean = () => next(["clean", "-p", "enodix-core"], build);
  build();
  return () => {
    stopped = true;
    if (!running?.pid || running.exitCode !== null) return;
    if (process.platform === "win32") {
      spawnSync("taskkill", ["/T", "/F", "/PID", String(running.pid)]);
    } else {
      process.kill(-running.pid);
    }
  };
}

const { rounds, keep, load: loaded, tests } = options(process.argv.slice(2));
const kept =
  keep && existsSync(keep) ? JSON.parse(readFileSync(keep, "utf8")) : [];
const run = ["nextest", "run", "--workspace"];
if (cargo([...run, "--no-run"]) !== 0) fail("the tests do not build");

rmSync(REPORT, { force: true });
const stop = loaded ? load() : () => {};
const status = cargo([
  ...run,
  "--profile",
  "stress",
  "--no-fail-fast",
  "--stress-count",
  String(rounds),
  ...tests,
]);
stop();
if (!existsSync(REPORT)) fail(`the tests did not run (exit code ${status})`);

const failed = failuresIn(readFileSync(REPORT, "utf8"));
// Something failed that the report does not name: never say that all is well.
if (status !== 0 && Object.keys(failed).length === 0)
  fail(`cargo nextest ended with ${status}, and its report names no test`);

const nights = withTonight(kept, {
  at: new Date().toISOString(),
  commit: spawnSync("git", ["rev-parse", "HEAD"], {
    cwd: ROOT,
    encoding: "utf8",
  }).stdout.trim(),
  rounds,
  failed,
});
if (keep) {
  mkdirSync(dirname(resolve(keep)), { recursive: true });
  writeFileSync(keep, `${JSON.stringify(nights, null, 1)}\n`);
}
const list = markdown(nights, `${process.platform} ${process.arch}`);
console.log(`\n${list}`);
if (process.env.GITHUB_STEP_SUMMARY)
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${list}\n`);

const repeated = again(listOf(nights));
if (repeated.length > 0)
  fail(`failed again: ${repeated.map((test) => test.name).join(", ")}`);
