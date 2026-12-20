// The release folder's shared files: the checksum list, shared by the release
// script and the Linux release run from Windows (both add files to the same
// folder), and the update manifest `latest.json`, which holds one entry per
// Windows architecture (#172): each build adds its own, and the release
// workflow puts the builds' manifests together.
//
//   node scripts/release-files.mjs latest [--platforms <a,b>] <out> <latest.json>...
//
// writes the manifests given, put together, to <out> (the release
// workflow's `collect` job); it fails unless they hold exactly the
// platforms of `--platforms` (by default every Windows architecture a
// release is built for, `UPDATER_PLATFORMS`), each with a signature and
// the url of its own installer.

import { createHash } from "node:crypto";
import {
  existsSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const CHECKSUMS = "SHA256SUMS.txt";
/** The update manifest the app checks (Tauri's format, plus `page`). */
export const LATEST = "latest.json";

/** What the builds are called on each architecture a release is built for
 * (`process.arch`): Tauri's names in the installer's and the packages' file
 * names, and the updater's platform in `latest.json` (#172). */
export const ARCHITECTURES = {
  x64: {
    windows: "x64",
    updater: "windows-x86_64",
    deb: "amd64",
    rpm: "x86_64",
    appimage: "amd64",
  },
  arm64: {
    windows: "arm64",
    updater: "windows-aarch64",
    deb: "arm64",
    rpm: "aarch64",
    appimage: "aarch64",
  },
};

function sha256(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

/** Writes `SHA256SUMS.txt` (`sha256sum` format) for every other file in
 * `folder`; returns the names of every file there, itself last. */
export function writeChecksums(folder) {
  const files = readdirSync(folder)
    .filter((name) => name !== CHECKSUMS)
    .sort();
  writeFileSync(
    join(folder, CHECKSUMS),
    files.map((name) => `${sha256(join(folder, name))}  ${name}\n`).join(""),
  );
  return [...files, CHECKSUMS];
}

function writeManifest(file, manifest) {
  writeFileSync(file, `${JSON.stringify(manifest, null, 2)}\n`);
}

/** Every updater platform a release is built for (`windows-x86_64`,
 * `windows-aarch64`): what the release's `latest.json` must hold. */
export const UPDATER_PLATFORMS = Object.values(ARCHITECTURES).map(
  (arch) => arch.updater,
);

/** Throws unless `entry` is what a build writes for `platform` of
 * `version`: exactly a non-empty `signature` and a `url` to that
 * architecture's installer (`..._<version>_<arch>-setup.exe`, the name
 * `release.mjs` gives it). */
function checkEntry(platform, entry, version) {
  const arch = Object.values(ARCHITECTURES).find((a) => a.updater === platform);
  if (!arch) throw new Error(`${platform} is not a platform a release builds`);
  if (!entry || typeof entry !== "object" || Array.isArray(entry))
    throw new Error(`${platform}'s entry is not an object`);
  const keys = Object.keys(entry).sort();
  if (keys.join() !== "signature,url")
    throw new Error(
      `${platform}'s entry must have exactly signature and url, not ${keys.join(", ") || "nothing"}`,
    );
  if (typeof entry.signature !== "string" || !entry.signature.trim())
    throw new Error(`${platform} has no signature`);
  const suffix = encodeURIComponent(`_${version}_${arch.windows}-setup.exe`);
  if (typeof entry.url !== "string" || !entry.url.endsWith(suffix))
    throw new Error(
      `${platform}'s url ${JSON.stringify(entry.url)} is not its installer (…${suffix})`,
    );
}

/** The manifests put together: one version, one page, each platform from
 * exactly one of them, each manifest with at least one, each entry as a
 * build writes it ([`checkEntry`]). With `platforms` (a list), the result
 * must hold exactly those. Throws on anything else. */
export function combineManifests(manifests, { platforms: expected } = {}) {
  if (!manifests.length) throw new Error("no manifest to put together");
  const [first] = manifests;
  const platforms = {};
  for (const manifest of manifests) {
    for (const field of ["version", "page"]) {
      if (manifest[field] !== first[field])
        throw new Error(
          `the manifests name different ${field}s: ${first[field]} and ${manifest[field]}`,
        );
    }
    const own = Object.entries(manifest.platforms ?? {});
    if (!own.length) throw new Error("a manifest has no platform");
    for (const [platform, entry] of own) {
      if (platforms[platform])
        throw new Error(`more than one manifest has ${platform}`);
      checkEntry(platform, entry, manifest.version);
      platforms[platform] = entry;
    }
  }
  if (expected) {
    const have = Object.keys(platforms).sort().join(", ");
    const want = [...expected].sort().join(", ");
    if (have !== want)
      throw new Error(
        `the manifests have the platforms ${have}, where the release needs ${want}`,
      );
  }
  const pubDates = manifests.map((m) => m.pub_date).filter(Boolean);
  return {
    ...first,
    ...(pubDates.length && { pub_date: pubDates.sort().at(-1) }),
    platforms,
  };
}

/** Takes `platform` out of `folder`'s manifest, and the manifest away if
 * that was its last: a build that fails then leaves no entry of its own. */
export function dropFromLatest(folder, platform) {
  const file = join(folder, LATEST);
  if (!existsSync(file)) return;
  const manifest = JSON.parse(readFileSync(file, "utf8"));
  delete manifest.platforms?.[platform];
  if (Object.keys(manifest.platforms ?? {}).length)
    writeManifest(file, manifest);
  else rmSync(file);
}

/** Writes `manifest` (one platform) as `folder`'s manifest, keeping the
 * other platforms already there for the same version and page (a build of
 * the other architecture into the same folder); a manifest of another
 * version or page is replaced. */
export function addToLatest(folder, manifest) {
  const file = join(folder, LATEST);
  let manifests = [manifest];
  if (existsSync(file)) {
    const earlier = JSON.parse(readFileSync(file, "utf8"));
    if (
      earlier.version === manifest.version &&
      earlier.page === manifest.page
    ) {
      for (const platform of Object.keys(manifest.platforms))
        delete earlier.platforms?.[platform];
      if (Object.keys(earlier.platforms ?? {}).length)
        manifests = [manifest, earlier];
    }
  }
  writeManifest(file, combineManifests(manifests));
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const [command, ...rest] = process.argv.slice(2);
  let expected = UPDATER_PLATFORMS;
  if (rest[0] === "--platforms") {
    expected = (rest[1] ?? "").split(",").filter(Boolean);
    rest.splice(0, 2);
  }
  const [out, ...inputs] = rest;
  if (command !== "latest" || !out || !inputs.length || !expected.length) {
    console.error(
      "usage: node scripts/release-files.mjs latest [--platforms <a,b>] <out> <latest.json>...",
    );
    process.exit(2);
  }
  try {
    const manifest = combineManifests(
      inputs.map((file) => JSON.parse(readFileSync(file, "utf8"))),
      { platforms: expected },
    );
    writeManifest(out, manifest);
    console.log(
      `${LATEST}: ${manifest.version}, ${Object.keys(manifest.platforms).join(", ")}`,
    );
  } catch (error) {
    console.error(`${LATEST}: ${error.message}`);
    process.exit(1);
  }
}
