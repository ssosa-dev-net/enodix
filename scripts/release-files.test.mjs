// Tests of the release folder's update manifest (scripts/release-files.mjs):
// `npm run test:release-files`.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  addToLatest,
  ARCHITECTURES,
  combineManifests,
  dropFromLatest,
  LATEST,
  UPDATER_PLATFORMS,
} from "./release-files.mjs";

const SCRIPT = join(
  dirname(fileURLToPath(import.meta.url)),
  "release-files.mjs",
);

/** The installer's name each architecture's build gives it (release.mjs,
 * and the names the workflow's collect job takes). */
const INSTALLER = {
  "windows-x86_64": (version) => `enodix_${version}_x64-setup.exe`,
  "windows-aarch64": (version) => `enodix_${version}_arm64-setup.exe`,
};

function manifest(platform, { version = "1.2.3", page = "https://p/" } = {}) {
  return {
    version,
    notes: `enodix ${version}`,
    pub_date: "2026-12-20T10:00:00Z",
    page,
    platforms: {
      [platform]: {
        signature: `sig-${platform}`,
        url: `https://github.com/o/r/releases/download/v${version}/${INSTALLER[platform](version)}`,
      },
    },
  };
}

const BOTH = { platforms: ["windows-x86_64", "windows-aarch64"] };

function folder(t) {
  const made = mkdtempSync(join(tmpdir(), "enodix-release-files-"));
  t.after(() => rmSync(made, { recursive: true, force: true }));
  return made;
}

const read = (dir) => JSON.parse(readFileSync(join(dir, LATEST), "utf8"));

test("each architecture has its own names and updater platform", () => {
  const values = (key) => Object.values(ARCHITECTURES).map((a) => a[key]);
  for (const key of ["windows", "updater", "deb", "rpm", "appimage"])
    assert.equal(new Set(values(key)).size, values(key).length, key);
  assert.equal(ARCHITECTURES.x64.updater, "windows-x86_64");
  assert.equal(ARCHITECTURES.arm64.updater, "windows-aarch64");
  assert.deepEqual(UPDATER_PLATFORMS, ["windows-x86_64", "windows-aarch64"]);
});

test("two builds' manifests are put together", () => {
  const both = combineManifests([
    manifest("windows-x86_64"),
    { ...manifest("windows-aarch64"), pub_date: "2026-12-20T11:00:00Z" },
  ]);
  assert.deepEqual(Object.keys(both.platforms).sort(), [
    "windows-aarch64",
    "windows-x86_64",
  ]);
  assert.equal(both.version, "1.2.3");
  assert.equal(both.pub_date, "2026-12-20T11:00:00Z");
});

test("manifests of different versions or pages, or one platform twice, are refused", () => {
  assert.throws(
    () =>
      combineManifests([
        manifest("windows-x86_64"),
        manifest("windows-aarch64", { version: "1.2.4" }),
      ]),
    /different versions/,
  );
  assert.throws(
    () =>
      combineManifests([
        manifest("windows-x86_64"),
        manifest("windows-aarch64", { page: "https://other/" }),
      ]),
    /different pages/,
  );
  assert.throws(
    () =>
      combineManifests([
        manifest("windows-x86_64"),
        manifest("windows-x86_64"),
      ]),
    /more than one manifest has windows-x86_64/,
  );
  assert.throws(() => combineManifests([]), /no manifest/);
});

test("the release's manifest needs exactly the platforms it is built for", () => {
  const x64 = manifest("windows-x86_64");
  const arm = manifest("windows-aarch64");
  assert.ok(combineManifests([x64, arm], BOTH));
  // One architecture alone is not a release's manifest.
  assert.throws(
    () => combineManifests([x64], BOTH),
    /have the platforms windows-x86_64, where the release needs windows-aarch64, windows-x86_64/,
  );
  // An ARM build that wrote no platform does not merge silently, with or
  // without the expected set.
  const empty = { ...arm, platforms: {} };
  assert.throws(() => combineManifests([x64, empty], BOTH), /has no platform/);
  assert.throws(() => combineManifests([x64, empty]), /has no platform/);
  const none = { ...arm };
  delete none.platforms;
  assert.throws(() => combineManifests([x64, none]), /has no platform/);
  // A platform a release does not build is refused.
  const other = manifest("windows-x86_64");
  other.platforms = { "linux-x86_64": other.platforms["windows-x86_64"] };
  assert.throws(
    () => combineManifests([x64, other]),
    /linux-x86_64 is not a platform a release builds/,
  );
});

test("each entry is exactly a signature and its own installer's url", () => {
  const x64 = manifest("windows-x86_64");
  const broken = (change) => {
    const arm = manifest("windows-aarch64");
    change(arm.platforms["windows-aarch64"]);
    return () => combineManifests([x64, arm], BOTH);
  };
  assert.throws(
    broken((e) => delete e.url),
    /must have exactly signature and url, not signature/,
  );
  assert.throws(
    broken((e) => delete e.signature),
    /must have exactly signature and url, not url/,
  );
  assert.throws(
    broken((e) => (e.extra = 1)),
    /must have exactly signature and url, not extra, signature, url/,
  );
  assert.throws(
    broken((e) => (e.signature = "  ")),
    /windows-aarch64 has no signature/,
  );
  assert.throws(
    broken((e) => (e.signature = 5)),
    /windows-aarch64 has no signature/,
  );
  // The x64 installer under the ARM64 platform, or another version's.
  assert.throws(
    broken((e) => (e.url = e.url.replace("_arm64-", "_x64-"))),
    /windows-aarch64's url .* is not its installer \(…_1\.2\.3_arm64-setup\.exe\)/,
  );
  assert.throws(
    broken((e) => (e.url = e.url.replace("_1.2.3_", "_1.2.2_"))),
    /is not its installer/,
  );
  assert.throws(
    broken((e) => (e.url = `${e.url}.zip`)),
    /is not its installer/,
  );
  const notObject = manifest("windows-aarch64");
  notObject.platforms["windows-aarch64"] =
    "https://x/enodix_1.2.3_arm64-setup.exe";
  assert.throws(
    () => combineManifests([x64, notObject]),
    /windows-aarch64's entry is not an object/,
  );
});

test("a build adds its platform beside the other architecture's", (t) => {
  const dir = folder(t);
  addToLatest(dir, manifest("windows-x86_64"));
  addToLatest(dir, manifest("windows-aarch64"));
  assert.deepEqual(Object.keys(read(dir).platforms).sort(), [
    "windows-aarch64",
    "windows-x86_64",
  ]);
  // Built again: its entry is replaced, the other kept.
  const again = manifest("windows-x86_64");
  again.platforms["windows-x86_64"].signature = "new";
  addToLatest(dir, again);
  assert.equal(read(dir).platforms["windows-x86_64"].signature, "new");
  assert.ok(read(dir).platforms["windows-aarch64"]);
});

test("a manifest of another version is replaced, not added to", (t) => {
  const dir = folder(t);
  addToLatest(dir, manifest("windows-aarch64", { version: "1.2.2" }));
  addToLatest(dir, manifest("windows-x86_64"));
  assert.deepEqual(Object.keys(read(dir).platforms), ["windows-x86_64"]);
  assert.equal(read(dir).version, "1.2.3");
});

test("a build about to start takes its own entry out first", (t) => {
  const dir = folder(t);
  addToLatest(dir, manifest("windows-x86_64"));
  addToLatest(dir, manifest("windows-aarch64"));
  dropFromLatest(dir, "windows-aarch64");
  assert.deepEqual(Object.keys(read(dir).platforms), ["windows-x86_64"]);
  dropFromLatest(dir, "windows-x86_64");
  assert.equal(existsSync(join(dir, LATEST)), false);
  dropFromLatest(dir, "windows-x86_64");
});

test("the command line writes the manifests put together, or fails", (t) => {
  const dir = folder(t);
  const a = join(dir, "a.json");
  const b = join(dir, "b.json");
  writeFileSync(a, JSON.stringify(manifest("windows-x86_64")));
  writeFileSync(b, JSON.stringify(manifest("windows-aarch64")));
  const out = join(dir, LATEST);
  const run = (...args) =>
    spawnSync(process.execPath, [SCRIPT, "latest", ...args], {
      encoding: "utf8",
    });
  const ok = run("--platforms", "windows-x86_64,windows-aarch64", out, a, b);
  assert.equal(ok.status, 0, ok.stderr);
  assert.equal(Object.keys(read(dir).platforms).length, 2);
  // Without --platforms it needs every architecture a release builds.
  assert.equal(run(out, a, b).status, 0);
  const alone = run(out, a);
  assert.equal(alone.status, 1);
  assert.match(alone.stderr, /where the release needs/);
  assert.equal(run("--platforms", "windows-x86_64", out, a).status, 0);
  assert.equal(run("--platforms", "", out, a).status, 2);
  const twice = spawnSync(process.execPath, [SCRIPT, "latest", out, a, a], {
    encoding: "utf8",
  });
  assert.equal(twice.status, 1);
  assert.match(twice.stderr, /more than one manifest/);
});
