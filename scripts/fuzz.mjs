// Runs the fuzz targets in fuzz/ (#500, #601): the parsers that read what a
// device, a proxy or a file from elsewhere brings, on inputs that a fuzzer
// makes up.
//
//   npm run fuzz                               every target, a minute each
//   npm run fuzz -- zmodem scp --seconds 600   those, ten minutes each
//   npm run fuzz -- --list                     the targets
//
// It needs Linux or macOS (WSL on Windows), rustup, which installs the nightly
// Rust that fuzz/rust-toolchain.toml names, and cargo-fuzz
// (`cargo install cargo-fuzz --locked --version 0.13.2`).
//
// Each target starts from its inputs in fuzz/seeds/<target>/ and what earlier
// runs found worth keeping in fuzz/corpus/<target>/ (not in the repository).
// An input fails when a rule of its driver is broken (crates/core/src/
// fuzzing.rs), when it takes longer than SLOWEST, or when it makes the process
// hold more than MEMORY. It is then in fuzz/artifacts/<target>/, the script
// goes on with the other targets and exits with 1 at the end.

import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, statSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const FUZZ = join(
  resolve(dirname(fileURLToPath(import.meta.url)), ".."),
  "fuzz",
);

/** The longest one input may take, in seconds: they take milliseconds. */
const SLOWEST = 10;
/** The most memory, in MiB: of the process, and of one allocation. */
const MEMORY = 1024;
const ONE_ALLOCATION = 64;
/** The longest input made up, in bytes: more than one read of any session. */
const LONGEST = 32 * 1024;

const targets = readdirSync(join(FUZZ, "fuzz_targets"))
  .map((file) => basename(file, ".rs"))
  .sort();

function fail(message) {
  console.error(`fuzz: ${message}`);
  process.exit(1);
}

function options(args) {
  const chosen = [];
  let seconds = 60;
  for (let at = 0; at < args.length; at += 1) {
    if (args[at] === "--list") {
      console.log(targets.join("\n"));
      process.exit(0);
    } else if (args[at] === "--seconds") {
      at += 1;
      seconds = Number(args[at]);
      if (!Number.isInteger(seconds) || seconds < 1)
        fail("--seconds takes a whole number of seconds");
    } else if (targets.includes(args[at])) {
      chosen.push(args[at]);
    } else {
      fail(`no target ${args[at]}; there are ${targets.join(", ")}`);
    }
  }
  return { chosen: chosen.length > 0 ? chosen : targets, seconds };
}

// In fuzz/, so that rustup takes the Rust named there. Sixteen codegen units:
// with cargo-fuzz's own choice, one, the core alone takes many minutes.
const BUILD = ["--fuzz-dir", ".", "--codegen-units", "16"];

function cargoFuzz(args, spawnOptions) {
  return ["cargo", ["fuzz", ...args], { cwd: FUZZ, ...spawnOptions }];
}

function build() {
  const done = spawnSync(
    ...cargoFuzz(["build", ...BUILD], { stdio: "inherit" }),
  );
  if (done.error) fail(`cannot run cargo: ${done.error.message}`);
  if (done.status !== 0)
    fail("the targets were not built (is cargo-fuzz installed?)");
}

/** The inputs that failed in `folder`, with when they were written. */
function failures(folder) {
  return new Map(
    readdirSync(folder).map((file) => [
      file,
      statSync(join(folder, file)).mtimeMs,
    ]),
  );
}

/** Runs one target for so many seconds; resolves to what it found. */
function run(target, seconds) {
  const artifacts = join(FUZZ, "artifacts", target);
  const corpus = join(FUZZ, "corpus", target);
  for (const folder of [artifacts, corpus])
    mkdirSync(folder, { recursive: true });
  const before = failures(artifacts);
  const args = [
    "run",
    ...BUILD,
    target,
    corpus,
    join(FUZZ, "seeds", target),
    "--",
    `-max_total_time=${seconds}`,
    `-timeout=${SLOWEST}`,
    `-rss_limit_mb=${MEMORY}`,
    `-malloc_limit_mb=${ONE_ALLOCATION}`,
    `-max_len=${LONGEST}`,
    "-print_final_stats=1",
  ];
  return new Promise((done) => {
    let output = "";
    const child = spawn(
      ...cargoFuzz(args, { stdio: ["ignore", "pipe", "pipe"] }),
    );
    for (const stream of [child.stdout, child.stderr])
      stream.on("data", (data) => {
        // The end tells what happened; a run writes a line for each find.
        output = (output + data).slice(-20_000);
      });
    child.on("error", (error) => fail(`cannot run cargo: ${error.message}`));
    child.on("close", (status) => {
      const found = [...failures(artifacts)]
        .filter(([file, at]) => before.get(file) !== at)
        .map(([file]) => join(artifacts, file));
      done({ target, status, output, found });
    });
  });
}

function report({ target, status, output, found }) {
  const ran = output.match(/number_of_executed_units: (\d+)/)?.[1];
  if (status === 0) {
    console.log(`${target}: ${ran ?? "?"} inputs, nothing found`);
    return;
  }
  console.log(`\n${target}: FAILED (exit ${status})\n${output}`);
  for (const file of found) {
    const input = readFileSync(file);
    console.log(`${target}: the input that failed is ${file}`);
    if (input.length <= 4096)
      console.log(`base64: ${input.toString("base64")}`);
  }
}

if (process.platform === "win32")
  fail("it needs Linux or macOS: run it in WSL");
const { chosen, seconds } = options(process.argv.slice(2));
build();
console.log(
  `fuzz: ${chosen.join(", ")}, ${seconds} s each, files in ${tmpdir()}`,
);
const waiting = [...chosen];
let failed = 0;
// One target on each processor.
await Promise.all(
  Array.from(
    { length: Math.min(availableParallelism(), waiting.length) },
    async () => {
      for (let target = waiting.shift(); target; target = waiting.shift()) {
        const result = await run(target, seconds);
        if (result.status !== 0) failed += 1;
        report(result);
      }
    },
  ),
);
if (failed > 0) fail(`${failed} of ${chosen.length} targets failed`);
