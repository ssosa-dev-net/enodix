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
} from "./release-files.mjs";

const SCRIPT = join(
  dirname(fileURLToPath(import.meta.url)),
  "release-files.mjs",
);

function manifest(platform, { version = "1.2.3", page = "https://p/" } = {}) {
  return {
    version,
    notes: `enodix ${version}`,
    pub_date: "2026-12-20T10:00:00Z",
    page,
    platforms: {
      [platform]: { signature: `sig-${platform}`, url: `u-${platform}` },
    },
  };
}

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
  const ok = spawnSync(process.execPath, [SCRIPT, "latest", out, a, b], {
    encoding: "utf8",
  });
  assert.equal(ok.status, 0, ok.stderr);
  assert.equal(Object.keys(read(dir).platforms).length, 2);
  const twice = spawnSync(process.execPath, [SCRIPT, "latest", out, a, a], {
    encoding: "utf8",
  });
  assert.equal(twice.status, 1);
  assert.match(twice.stderr, /more than one manifest/);
});
