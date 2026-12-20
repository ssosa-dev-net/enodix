// The release folder's shared files: the checksum list, shared by the release
// script and the Linux release run from Windows (both add files to the same
// folder), and the update manifest `latest.json`, which holds one entry per
// Windows architecture (#172): each build adds its own, and the release
// workflow puts the builds' manifests together.
//
//   node scripts/release-files.mjs latest <out> <latest.json>...
//
// writes the manifests given, put together, to <out> (the release
// workflow's `collect` job).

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

/** The manifests put together: one version, one page, each platform from
 * exactly one of them. Throws on anything else. */
export function combineManifests(manifests) {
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
    for (const [platform, entry] of Object.entries(manifest.platforms ?? {})) {
      if (platforms[platform])
        throw new Error(`more than one manifest has ${platform}`);
      platforms[platform] = entry;
    }
  }
  if (!Object.keys(platforms).length)
    throw new Error("the manifests have no platform");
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
  const [command, out, ...inputs] = process.argv.slice(2);
  if (command !== "latest" || !out || !inputs.length) {
    console.error(
      "usage: node scripts/release-files.mjs latest <out> <latest.json>...",
    );
    process.exit(2);
  }
  try {
    const manifest = combineManifests(
      inputs.map((file) => JSON.parse(readFileSync(file, "utf8"))),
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
