// Tests of the updater's keys (scripts/updater-keys.mjs), with key pairs made
// for the run: `npm run test:release-files`.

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
import { dirname, join, resolve } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  contentsOf,
  keyId,
  publicKey,
  RELEASE_KEY_FILE,
  SPARE_KEY_FILE,
  spareFor,
  sparePublicKey,
  verifySignature,
  whichKey,
} from "./updater-keys.mjs";

const TAURI = join(
  resolve(dirname(fileURLToPath(import.meta.url)), ".."),
  "node_modules/@tauri-apps/cli/tauri.js",
);
const PASSWORD = "enodix-test";
const folder = mkdtempSync(join(tmpdir(), "enodix-updater-keys-"));
after(() => rmSync(folder, { recursive: true, force: true }));

function tauri(...args) {
  const done = spawnSync(process.execPath, [TAURI, "signer", ...args], {
    encoding: "utf8",
  });
  assert.equal(done.status, 0, done.stderr);
}

function makeKey(name) {
  const file = join(folder, `${name}.key`);
  tauri("generate", "--ci", "-w", file, "-p", PASSWORD);
  return { file, pub: readFileSync(`${file}.pub`, "utf8") };
}

const release = makeKey("release");
const spare = makeKey("spare");
const stranger = makeKey("stranger");
const keys = { release: publicKey(release.pub), spare: publicKey(spare.pub) };

test("the public keys in the repository are two different keys", () => {
  const pub = publicKey(contentsOf(RELEASE_KEY_FILE));
  if (existsSync(SPARE_KEY_FILE))
    assert.ok(sparePublicKey(contentsOf(SPARE_KEY_FILE), pub));
});

test("a key's id is the one its .pub file names", () => {
  const [comment] = Buffer.from(spare.pub, "base64").toString().split("\n");
  assert.ok(comment.endsWith(keyId(keys.spare)), comment);
});

test("a spare key must be a key, and not the release key", () => {
  assert.equal(sparePublicKey(spare.pub, keys.release), spare.pub.trim());
  assert.throws(
    () => sparePublicKey(release.pub, keys.release),
    /is the release key itself/,
  );
  for (const wrong of ["", "nonsense", readFileSync(spare.file, "utf8")])
    assert.throws(
      () => sparePublicKey(wrong, keys.release),
      /spare public key is not a minisign public key/,
    );
});

test("a key file the app could not read is refused", () => {
  const text = spare.pub.trim();
  for (const unreadable of [
    Buffer.from(`\ufeff${text}`, "utf16le").toString("utf8"),
    `${text.slice(0, 60)}\r\n${text.slice(60)}`,
    `"${text}"`,
  ])
    assert.throws(
      () => sparePublicKey(unreadable, keys.release),
      /is not a minisign public key/,
    );
});

test("a build carries the committed spare key only beside its release key", () => {
  const files = {
    releaseFile: `${release.file}.pub`,
    spareFile: `${spare.file}.pub`,
  };
  const without = { ...files, spareFile: join(folder, "none.pub") };
  const text = spare.pub.trim();
  assert.equal(spareFor(release.pub, files), text);
  assert.equal(spareFor(release.pub, without), null);
  // Another release key (a test's build): only a spare key it is given.
  assert.equal(spareFor(stranger.pub, files), null);
  const given = `${spare.file}.pub`;
  assert.equal(spareFor(stranger.pub, { ...files, given }), text);
  assert.throws(
    () => spareFor(release.pub, { ...without, given: release.pub }),
    /is the release key itself/,
  );
});

test("a signature is accepted for its own key and file only", () => {
  const file = join(folder, "setup.exe");
  writeFileSync(file, "an installer");
  tauri(
    "sign",
    "-f",
    spare.file,
    "-p",
    PASSWORD,
    "--app-version",
    "1.2.3",
    file,
  );
  const signature = readFileSync(`${file}.sig`, "utf8");
  assert.match(verifySignature(file, signature, keys.spare), /version:1\.2\.3/);
  assert.throws(
    () => verifySignature(file, signature, keys.release),
    /signed with another key/,
  );
  writeFileSync(file, "another installer");
  assert.throws(
    () => verifySignature(file, signature, keys.spare),
    /does not match the file/,
  );
});

test("a private key file is told apart, and a wrong password is said", () => {
  assert.equal(whichKey(release.file, keys, PASSWORD), "release");
  assert.equal(whichKey(spare.file, keys, PASSWORD), "spare");
  assert.equal(whichKey(stranger.file, keys, PASSWORD), null);
  assert.throws(
    () => whichKey(spare.file, keys, "wrong"),
    /could not be opened/,
  );
});
