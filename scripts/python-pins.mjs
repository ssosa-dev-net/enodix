// Writes python/constraints.txt from python/constraints.in: every library
// the app's Python setup can install and everything they need, each at one
// exact version with the SHA-256 of its files (#98, #501).
//
//   npm run python:pins                 (keeps the versions that still fit)
//   npm run python:pins -- --upgrade    (takes the newest that fit)
//
// Needs uv (https://docs.astral.sh/uv/) and the network. The hashes are of
// every file of a version, so one list serves every platform and Python.
// The `# via` lines say what needs a library: the setup reads them to
// install only what the ticked libraries need.
//
// It then checks that every platform and Python the setup takes has a
// ready-made file of each library, and fails naming the one that lacks one.
//
// pyeapi is published as a source package only; the app ships a wheel of it
// (scripts/pyeapi-wheel.mjs), so its hash here is that wheel's.

import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  CONSTRAINTS,
  makePyeapiWheel,
  PACKAGE,
  VERSION,
  WHEEL,
} from "./pyeapi-wheel.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function fail(message) {
  console.error(`python:pins: ${message}`);
  process.exit(1);
}

const done = spawnSync(
  "uv",
  [
    ...["pip", "compile", "python/constraints.in"],
    ...["--universal", "--python-version", "3.10"],
    ...["--only-binary", ":all:", "--no-binary", PACKAGE],
    ...["--generate-hashes", "--quiet", "-o", "python/constraints.txt"],
    ...process.argv.slice(2),
  ],
  {
    cwd: ROOT,
    stdio: "inherit",
    env: { ...process.env, UV_CUSTOM_COMPILE_COMMAND: "npm run python:pins" },
  },
);
if (done.error) fail(`cannot run uv: ${done.error.message}`);
if (done.status !== 0) fail(`uv exited with ${done.status}`);

const text = readFileSync(CONSTRAINTS, "utf8");
const entry = new RegExp(
  `^${PACKAGE}==(\\S+) \\\\\\n(?: +--hash=\\S+(?: \\\\)?\\n)+`,
  "m",
);
const found = entry.exec(text);
if (!found) fail(`${CONSTRAINTS} has no hashes for ${PACKAGE}`);
if (found[1] !== VERSION)
  fail(
    `uv chose ${PACKAGE} ${found[1]}, but scripts/pyeapi-wheel.mjs builds ${VERSION}: change it there`,
  );
const { data, hash } = await makePyeapiWheel();
writeFileSync(
  CONSTRAINTS,
  text.replace(entry, `${PACKAGE}==${VERSION} \\\n    --hash=sha256:${hash}\n`),
);

/** The platforms (as uv names them) and Pythons the setup takes: the oldest
 * of each is the core's `setup_minimum` (crates/core/src/python.rs). */
const SUPPORTED = {
  "x86_64-pc-windows-msvc": ["3.10", "3.11", "3.12", "3.13", "3.14", "3.15"],
  "aarch64-pc-windows-msvc": ["3.12", "3.13", "3.14", "3.15"],
  "x86_64-manylinux_2_28": ["3.10", "3.11", "3.12", "3.13", "3.14", "3.15"],
  "aarch64-manylinux_2_28": ["3.10", "3.11", "3.12", "3.13", "3.14", "3.15"],
};
const check = join(ROOT, "target", "python-pins");
mkdirSync(check, { recursive: true });
writeFileSync(join(check, WHEEL), data);
writeFileSync(
  join(check, "requirements.txt"),
  readFileSync(CONSTRAINTS, "utf8").replace(
    `\n${PACKAGE}==${VERSION} `,
    `\n./${WHEEL} `,
  ),
);
for (const [platform, versions] of Object.entries(SUPPORTED))
  for (const version of versions) {
    const tried = spawnSync(
      "uv",
      [
        ...["pip", "install", "--dry-run", "--quiet", "--target", "installed"],
        ...["--python-platform", platform, "--python-version", version],
        ...["--require-hashes", "--only-binary", ":all:"],
        ...["--requirement", "requirements.txt"],
      ],
      { cwd: check, stdio: "inherit" },
    );
    if (tried.status !== 0)
      fail(`the list cannot be installed on ${platform} with ${version}`);
  }
console.log(
  `python:pins: ${CONSTRAINTS}, checked for ${Object.keys(SUPPORTED).join(", ")}`,
);
