// Builds what the update-path check needs (#88): an "old" and a "new"
// installer signed with a THROWAWAY test key made for this run, and the
// manifests the check's local server offers. Nothing here touches the real
// release key: the test key pair is generated below, the build gets only
// it, and the real key's variables are replaced, never read.
//
//   npm run test:update:build
//   npm run test:installer:sandbox -- --old <older setup.exe> --update target/update-path
//
// What it makes in target/update-path/:
//
//   old/enodix_<old>_x64-setup.exe(.sig)   version 0.0.1, the test public key
//                                          and the test server's address built in
//   new/enodix_<new>_x64-setup.exe(.sig)   the current version, same key and address
//   latest-good.json     offers the new installer (what a real release serves)
//   latest-forged.json   offers the OLD installer and its genuine signature
//                        under version 99.0.0 (a downgrade passed off as new)
//   update-test.json     the versions, file names and port, read by the sandbox
//
// The updater's address and public key are build-time settings of the
// release script (ENODIX_UPDATE_ENDPOINT, ENODIX_UPDATER_PUBKEY), the same
// ones a real release uses, so a release build gains no way to be redirected
// at run time. The address is https://localhost:<port>/latest.json: the
// sandbox makes a certificate for localhost, trusts it in its own Windows
// and serves the files over https (`scripts/update-path-server.mjs`).
//
// The versions are set by rewriting Cargo.toml and package.json for the
// old build and put back (with Cargo.lock and package-lock.json) from git
// afterwards, so the working tree must have no changes to those files.

import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(ROOT, "target", "update-path");
const TAURI = join(ROOT, "node_modules", "@tauri-apps", "cli", "tauri.js");
const VERSION_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  "package.json",
  "package-lock.json",
];
/** The old copy's version: lower than any release. */
const OLD_VERSION = "0.0.1";
/** The version the forged manifest announces. */
const FORGED_VERSION = "99.0.0";
const PORT = 8443;
const ADDRESS = `https://localhost:${PORT}`;
/** The password of the throwaway key (it protects nothing). */
const TEST_PASSWORD = "enodix-update-path-test";

/** Throws, so that the cleanup below always runs: only the top level exits. */
function fail(message) {
  throw new Error(message);
}

/** What a failed or interrupted run must put back. */
let keyFolder = null;
let versionChanged = false;
function cleanup() {
  if (keyFolder) rmSync(keyFolder, { recursive: true, force: true });
  keyFolder = null;
  if (versionChanged) {
    versionChanged = false;
    spawnSync("git", ["checkout", "--", ...VERSION_FILES], { cwd: ROOT });
  }
}
process.on("SIGINT", () => {
  cleanup();
  process.exit(130);
});

function run(command, args, env = {}) {
  const done = spawnSync(command, args, {
    cwd: ROOT,
    stdio: "inherit",
    env: { ...process.env, ...env },
  });
  if (done.status !== 0) fail(`${command} ${args.join(" ")} failed`);
}

function git(...args) {
  const done = spawnSync("git", args, { cwd: ROOT, encoding: "utf8" });
  if (done.status !== 0) fail(`git ${args.join(" ")}: ${done.stderr}`);
  return done.stdout;
}

function currentVersion() {
  return JSON.parse(readFileSync(join(ROOT, "package.json"), "utf8")).version;
}

/** Sets the version in Cargo.toml's [workspace.package] and package.json. */
function setVersion(from, to) {
  const cargo = join(ROOT, "Cargo.toml");
  const text = readFileSync(cargo, "utf8");
  const next = text.replace(
    /(\[workspace\.package\][^[]*?\nversion\s*=\s*")[^"]+(")/,
    `$1${to}$2`,
  );
  if (next === text && from !== to) fail("no version in Cargo.toml");
  writeFileSync(cargo, next);
  const pkg = join(ROOT, "package.json");
  writeFileSync(
    pkg,
    readFileSync(pkg, "utf8").replace(
      `"version": "${from}"`,
      `"version": "${to}"`,
    ),
  );
}

function build(folder, key, version) {
  rmSync(folder, { recursive: true, force: true });
  mkdirSync(folder, { recursive: true });
  run(process.execPath, [join(ROOT, "scripts", "release.mjs")], {
    // Everything the release script reads, set here: the real key's
    // variables (if the shell has them) are replaced by the test key's.
    TAURI_SIGNING_PRIVATE_KEY: key.privateFile,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: TEST_PASSWORD,
    ENODIX_UPDATER_PUBKEY: key.publicFile,
    ENODIX_UPDATE_ENDPOINT: `${ADDRESS}/latest.json`,
    ENODIX_RELEASE_URL: `${ADDRESS}/${folder.endsWith("old") ? "old" : "new"}/`,
    ENODIX_RELEASE_OUT: folder,
    ENODIX_RELEASE_NOTES: `update-path check, ${version}`,
  });
}

function main() {
  if (process.platform !== "win32") fail("the installer is built on Windows");
  const dirty = git("status", "--porcelain", "--", ...VERSION_FILES).trim();
  if (dirty)
    fail(`these files have changes; commit or undo them first:\n${dirty}`);

  const newVersion = currentVersion();
  if (newVersion === OLD_VERSION) fail(`the current version is ${OLD_VERSION}`);

  // The throwaway key pair, outside the repository (the release script
  // refuses a key inside it), deleted at the end.
  keyFolder = mkdtempSync(join(tmpdir(), "enodix-update-test-key-"));
  const key = {
    privateFile: join(keyFolder, "test-updater.key"),
    publicFile: join(keyFolder, "test-updater.key.pub"),
  };
  run(process.execPath, [
    TAURI,
    "signer",
    "generate",
    "--ci",
    "-w",
    key.privateFile,
    "-p",
    TEST_PASSWORD,
  ]);
  if (!existsSync(key.publicFile)) fail("the test key pair was not written");

  rmSync(OUT, { recursive: true, force: true });
  mkdirSync(OUT, { recursive: true });
  versionChanged = true;
  setVersion(newVersion, OLD_VERSION);
  // Cargo.lock names the workspace members by version, and the release
  // script runs `cargo metadata --locked`: bring the lock in line (only the
  // members' entries change; cleanup() restores it).
  run("cargo", ["update", "--workspace", "--offline"]);
  build(join(OUT, "old"), key, OLD_VERSION);
  git("checkout", "--", ...VERSION_FILES);
  versionChanged = false;
  build(join(OUT, "new"), key, newVersion);
  cleanup(); // the key deleted

  const installer = (folder, version) => {
    const name = `enodix_${version}_x64-setup.exe`;
    if (!existsSync(join(OUT, folder, name))) fail(`no ${folder}/${name}`);
    return name;
  };
  const oldName = installer("old", OLD_VERSION);
  const newName = installer("new", newVersion);
  const good = JSON.parse(
    readFileSync(join(OUT, "new", "latest.json"), "utf8"),
  );
  const oldSignature = readFileSync(join(OUT, "old", `${oldName}.sig`), "utf8");
  const forged = {
    ...good,
    version: FORGED_VERSION,
    notes: "an older signed installer under a higher version number",
    platforms: {
      "windows-x86_64": {
        signature: oldSignature.trim(),
        url: `${ADDRESS}/old/${oldName}`,
      },
    },
  };
  writeFileSync(join(OUT, "latest-good.json"), JSON.stringify(good, null, 2));
  writeFileSync(
    join(OUT, "latest-forged.json"),
    JSON.stringify(forged, null, 2),
  );
  // The old build's own manifest and the one the server answers with are not
  // needed beside these.
  rmSync(join(OUT, "old", "latest.json"), { force: true });
  rmSync(join(OUT, "new", "latest.json"), { force: true });
  for (const folder of ["old", "new"]) {
    for (const name of readdirSync(join(OUT, folder))) {
      if (!/-setup\.exe(\.sig)?$/.test(name))
        rmSync(join(OUT, folder, name), { force: true });
    }
  }
  writeFileSync(
    join(OUT, "update-test.json"),
    JSON.stringify(
      {
        port: PORT,
        oldVersion: OLD_VERSION,
        newVersion,
        forgedVersion: FORGED_VERSION,
        oldInstaller: `old/${oldName}`,
        newInstaller: `new/${newName}`,
      },
      null,
      2,
    ),
  );
  console.log(
    `\nupdate-path-build: ${oldName} (old, ${OLD_VERSION}) and ${newName} (new) are in ${OUT}, signed with a throwaway key that is now deleted.\n` +
      `Run: npm run test:installer:sandbox -- --old <previous release's setup.exe> --update ${OUT}`,
  );
}

let code = 0;
try {
  main();
} catch (error) {
  console.error(`update-path-build: ${error.message}`);
  code = 1;
} finally {
  cleanup();
}
process.exit(code);
