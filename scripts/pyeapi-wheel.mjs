// Builds the wheel of pyeapi, which NAPALM needs and which its authors
// publish as a source package only (#501). Without it `pip` would run that
// package's build code on the user's computer; with it the app's Python
// setup installs nothing but ready-made packages.
//
//   node scripts/pyeapi-wheel.mjs [output folder]   (default target/release/python)
//
// The release script runs it and ships the wheel beside the app's own
// (scripts/release.mjs), and so does `npm run test:python`. The source
// package is downloaded from PyPI and refused unless it has the SHA-256
// below; its build code never runs (the wheel is its `pyeapi` folder, its
// metadata and its licence). The wheel is the same bytes everywhere, so
// python/constraints.txt names its SHA-256 like any other package's: the
// build fails if it differs, and the setup refuses a wheel that does.
//
// For a new version, change VERSION, SOURCE_URL and SOURCE_SHA256 (all on
// https://pypi.org/project/pyeapi/#files), then run `npm run python:pins`.

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

import { recordLine, RELEASE_FOLDER, zip } from "./build-wheel.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
/** The versions and hashes the app's Python setup installs with. */
export const CONSTRAINTS = join(ROOT, "python", "constraints.txt");

export const PACKAGE = "pyeapi";
export const VERSION = "1.0.4";
const SOURCE_URL =
  "https://files.pythonhosted.org/packages/32/af/23dd251e108807a31a19d8f6ea7040ba597d2c67f6716c82e5428fd9ce91/pyeapi-1.0.4.tar.gz";
const SOURCE_SHA256 =
  "05920677246823cd3dddf7d4d0f831fbc86fd416f356706a03bc56a291d78f3d";

export const WHEEL = `${PACKAGE}-${VERSION}-py3-none-any.whl`;

const sha256 = (data) => createHash("sha256").update(data).digest("hex");

/** The source package, checked. */
async function download() {
  let failure;
  for (let attempt = 1; attempt <= 4; attempt++) {
    if (attempt > 1)
      await new Promise((done) => setTimeout(done, 2 ** attempt * 1000));
    try {
      const answer = await fetch(SOURCE_URL, {
        signal: AbortSignal.timeout(60_000),
      });
      if (!answer.ok) throw new Error(`HTTP ${answer.status}`);
      const data = Buffer.from(await answer.arrayBuffer());
      const found = sha256(data);
      if (found === SOURCE_SHA256) return data;
      failure = new Error(`its SHA-256 is ${found}, not ${SOURCE_SHA256}`);
      break; // another try would give the same file
    } catch (error) {
      failure = error;
    }
  }
  const cause = failure.cause ? ` (${failure.cause.message})` : "";
  throw new Error(`${SOURCE_URL}: ${failure.message}${cause}`);
}

/** The regular files of the tar archive `data`, by path. */
function untar(data) {
  const files = new Map();
  const text = (from, length) =>
    data
      .subarray(from, from + length)
      .toString("utf8")
      .replace(/\0.*$/s, "");
  for (let at = 0; at + 512 <= data.length && data[at] !== 0;) {
    const size = parseInt(text(at + 124, 12).trim() || "0", 8);
    const type = text(at + 156, 1);
    const prefix = text(at + 345, 155);
    const name = (prefix ? `${prefix}/` : "") + text(at, 100);
    if (type === "" || type === "0")
      files.set(name, data.subarray(at + 512, at + 512 + size));
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return files;
}

/**
 * What the package needs, as a wheel's metadata says it, from the source
 * package's `requires.txt`: names, then `[extra]` sections.
 */
function requirements(requires) {
  const lines = [];
  let extra = null;
  for (const line of requires.split(/\r?\n/).filter(Boolean)) {
    const section = /^\[([\w.-]+)\]$/.exec(line);
    if (section) extra = section[1];
    // A section with a marker (`[extra:python_version<"3"]`) has none here.
    else if (line.startsWith("["))
      throw new Error(`requires.txt has a section this cannot read: ${line}`);
    else
      lines.push(
        `Requires-Dist: ${line}${extra ? `; extra == "${extra}"` : ""}`,
      );
  }
  return lines;
}

/** The wheel's bytes, from the source package's. */
function wheelOf(source) {
  const files = untar(gunzipSync(source));
  const top = `${PACKAGE}-${VERSION}/`;
  const read = (name) => {
    const data = files.get(top + name);
    if (!data) throw new Error(`the source package has no ${name}`);
    return data;
  };
  const distInfo = `${PACKAGE}-${VERSION}.dist-info`;
  const entries = [...files.keys()]
    .filter((name) => name.startsWith(`${top}${PACKAGE}/`))
    .map((name) => name.slice(top.length))
    .sort()
    .map((name) => ({ name, data: read(name) }));
  // The headers end at the first empty line; the description follows.
  const info = read("PKG-INFO").toString("utf8").replaceAll("\r\n", "\n");
  const end = info.indexOf("\n\n");
  const needs = requirements(
    read(`${PACKAGE}.egg-info/requires.txt`).toString("utf8"),
  );
  entries.push(
    {
      name: `${distInfo}/METADATA`,
      data: Buffer.from(
        `${info.slice(0, end)}\n${needs.join("\n")}${info.slice(end)}`,
      ),
    },
    {
      name: `${distInfo}/WHEEL`,
      data: Buffer.from(
        [
          "Wheel-Version: 1.0",
          "Generator: enodix pyeapi-wheel.mjs",
          "Root-Is-Purelib: true",
          "Tag: py3-none-any",
          "",
        ].join("\n"),
      ),
    },
    { name: `${distInfo}/LICENSE`, data: read("LICENSE") },
  );
  const record = [
    ...entries.map(({ name, data }) => recordLine(name, data)),
    `${distInfo}/RECORD,,`,
    "",
  ].join("\n");
  entries.push({ name: `${distInfo}/RECORD`, data: Buffer.from(record) });
  return zip(entries, { stored: true });
}

/**
 * What the third-party notices say of the wheel in `outDir`, which the
 * release ships: its licence, from the wheel itself.
 */
export function pyeapiNotice(outDir = RELEASE_FOLDER) {
  const wheel = readFileSync(join(outDir, WHEEL));
  // The entries are stored as they are, one after another (`zip`).
  const licence = `${PACKAGE}-${VERSION}.dist-info/LICENSE`;
  for (let at = 0; wheel.readUInt32LE(at) === 0x04034b50;) {
    const size = wheel.readUInt32LE(at + 18);
    const name = at + 30;
    const data = name + wheel.readUInt16LE(at + 26);
    if (wheel.toString("utf8", name, data) === licence)
      return {
        kind: "Python package",
        name: PACKAGE,
        version: VERSION,
        licence: "BSD-3-Clause",
        source: `https://pypi.org/project/${PACKAGE}/${VERSION}/`,
        files: [
          { name: "LICENSE", text: wheel.toString("utf8", data, data + size) },
        ],
      };
    at = data + size;
  }
  throw new Error(`${WHEEL} has no ${licence}`);
}

/** The SHA-256 constraints.txt lists for the wheel. */
function listedHash() {
  const lines = readFileSync(CONSTRAINTS, "utf8").split(/\r?\n/);
  const at = lines.findIndex((line) =>
    line.startsWith(`${PACKAGE}==${VERSION} `),
  );
  return /--hash=sha256:([0-9a-f]{64})/.exec(lines[at + 1] ?? "")?.[1];
}

/** The wheel, built from the checked source package: `{ data, hash }`. */
export async function makePyeapiWheel() {
  const data = wheelOf(await download());
  return { data, hash: sha256(data) };
}

/**
 * Builds the wheel into `outDir` and returns its path; fails if it is not
 * the one python/constraints.txt lists. A wheel already there with that
 * SHA-256 is kept (nothing is downloaded).
 */
export async function buildPyeapiWheel(outDir = RELEASE_FOLDER) {
  const listed = listedHash();
  if (!listed)
    throw new Error(`${CONSTRAINTS} lists no hash for ${PACKAGE} ${VERSION}`);
  const file = join(outDir, WHEEL);
  try {
    if (sha256(readFileSync(file)) === listed) return file;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  const { data, hash } = await makePyeapiWheel();
  if (hash !== listed)
    throw new Error(
      `the wheel's SHA-256 is ${hash}, but ${CONSTRAINTS} lists ${listed}`,
    );
  mkdirSync(outDir, { recursive: true });
  writeFileSync(file, data);
  return file;
}

if (resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  const out = process.argv[2] ? resolve(process.argv[2]) : undefined;
  console.log(`pyeapi-wheel: ${await buildPyeapiWheel(out)}`);
}
