// The updater's keys (docs/dev/releasing.md): the release key signs each
// installer, and the spare key (#175) is one that installed copies trust as
// well, kept offline for the day the release key is lost or leaks. Both are
// minisign keys as `tauri signer generate` makes them. This reads their
// public halves and checks signatures the way the updater will, for
// scripts/release.mjs, and says which of the two a private key file is:
//
//   npm run update-key:check -- <private key file>
//
// asks for the key's password (typed at Tauri's own prompt, never kept or
// shown), signs a throwaway file with it and compares the signature with the
// public keys in src-tauri/. It changes nothing.

import { spawnSync } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
/** The public halves the app is built with. The spare one is optional. */
export const RELEASE_KEY_FILE = join(ROOT, "src-tauri", "updater-key.pub");
export const SPARE_KEY_FILE = join(ROOT, "src-tauri", "updater-spare-key.pub");

/** A value that is either a file's path or the contents themselves. */
export function contentsOf(value) {
  return existsSync(value) && statSync(value).isFile()
    ? readFileSync(value, "utf8").trim()
    : value.trim();
}

/** The lines of a base64-wrapped minisign file (Tauri's .pub and .sig). */
function minisignLines(base64) {
  return Buffer.from(base64.trim(), "base64").toString("utf8").split(/\r?\n/);
}

/** Whether `text` is base64 and nothing else. Node skips what it can't read,
 * and the app does not: a key file saved as UTF-16, or with a line break in
 * it, would pass here and be no key there. */
function isStrictBase64(text) {
  return Buffer.from(text, "base64").toString("base64") === text;
}

/** Reads a public key (a `.pub` file's contents); throws if it is not one,
 * as the app reads it. */
export function publicKey(base64) {
  const [, line] = minisignLines(base64);
  if (!isStrictBase64(base64.trim()) || !isStrictBase64((line ?? "").trim()))
    throw new Error("the updater public key is not a minisign public key");
  const raw = Buffer.from(line ?? "", "base64");
  if (raw.length !== 42 || raw.subarray(0, 2).toString() !== "Ed") {
    throw new Error("the updater public key is not a minisign public key");
  }
  return {
    id: raw.subarray(2, 10),
    key: createPublicKey({
      key: {
        kty: "OKP",
        crv: "Ed25519",
        x: raw.subarray(10).toString("base64url"),
      },
      format: "jwk",
    }),
  };
}

/** The key id as minisign prints it ("minisign public key: 9DF6..."). */
export function keyId(pub) {
  return Buffer.from(pub.id).reverse().toString("hex").toUpperCase();
}

/** The spare public key's contents, checked: throws unless it is a key and
 * another one than the release key (`pub`), which could not replace itself. */
export function sparePublicKey(base64, pub) {
  let spare;
  try {
    spare = publicKey(base64);
  } catch {
    throw new Error("the spare public key is not a minisign public key");
  }
  if (spare.id.equals(pub.id))
    throw new Error("the spare public key is the release key itself");
  return base64.trim();
}

/** The spare public key a build with the release key `pubkey` carries: the
 * one given (a path or the contents), else the committed one if `pubkey` is
 * the committed release key (a test's build with another key does not get
 * it), else null. Throws if it is no key or the release key. */
export function spareFor(
  pubkey,
  { given, releaseFile = RELEASE_KEY_FILE, spareFile = SPARE_KEY_FILE } = {},
) {
  const committed =
    existsSync(spareFile) &&
    existsSync(releaseFile) &&
    contentsOf(releaseFile) === pubkey.trim();
  const source = given || (committed ? spareFile : null);
  return source ? sparePublicKey(contentsOf(source), publicKey(pubkey)) : null;
}

/** Checks `file` against its signature the way the updater will. Returns
 * the signature's trusted comment; throws if the signature is not `pub`'s
 * for this file. */
export function verifySignature(file, signature, pub) {
  const lines = minisignLines(signature);
  const sig = Buffer.from(lines[1] ?? "", "base64");
  const trusted = (lines[2] ?? "").replace(/^trusted comment: /, "");
  const global = Buffer.from(lines[3] ?? "", "base64");
  if (sig.length !== 74)
    throw new Error(`${basename(file)}'s signature is not readable`);
  const algorithm = sig.subarray(0, 2).toString();
  if (!sig.subarray(2, 10).equals(pub.id)) {
    throw new Error(
      `${basename(file)} was signed with another key than the public key given: ` +
        "check TAURI_SIGNING_PRIVATE_KEY and the public key",
    );
  }
  const data = readFileSync(file);
  const message =
    algorithm === "ED" ? createHash("blake2b512").update(data).digest() : data;
  if (!verify(null, message, pub.key, sig.subarray(10))) {
    throw new Error(`${basename(file)}'s signature does not match the file`);
  }
  const signed = Buffer.concat([sig.subarray(10), Buffer.from(trusted)]);
  if (!verify(null, signed, pub.key, global)) {
    throw new Error(`${basename(file)}'s signature comment does not match`);
  }
  return trusted;
}

/** Which of `keys` ({ name: public key }) made `signature` for `file`; null
 * if none did. */
export function signedBy(file, signature, keys) {
  for (const [name, pub] of Object.entries(keys)) {
    try {
      verifySignature(file, signature, pub);
      return name;
    } catch {
      // Another key's.
    }
  }
  return null;
}

/** Signs a throwaway file with the private key in `keyFile`, asking for its
 * password, and returns which of `keys` it is (null: neither). `password` is
 * for the tests only. */
export function whichKey(keyFile, keys, password) {
  const folder = mkdtempSync(join(tmpdir(), "enodix-key-check-"));
  try {
    const file = join(folder, "check.txt");
    writeFileSync(file, "enodix updater key check\n");
    const env = { ...process.env };
    for (const name of Object.keys(env))
      if (name.toUpperCase().startsWith("TAURI_SIGNING_")) delete env[name];
    if (password !== undefined)
      env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD = password;
    const tauri = join(ROOT, "node_modules", "@tauri-apps", "cli", "tauri.js");
    // The prompt needs the terminal; what the signer prints is not needed.
    const done = spawnSync(
      process.execPath,
      [tauri, "signer", "sign", "--app-version", "0.0.0", "-f", keyFile, file],
      { env, stdio: ["inherit", "ignore", "inherit"] },
    );
    if (done.status !== 0 || !existsSync(`${file}.sig`))
      throw new Error("the key could not be opened (wrong password or file)");
    return signedBy(file, readFileSync(`${file}.sig`, "utf8"), keys);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const [keyFile] = process.argv.slice(2);
  if (!keyFile) {
    console.error("usage: npm run update-key:check -- <private key file>");
    process.exit(2);
  }
  try {
    if (!existsSync(keyFile)) throw new Error(`no such file: ${keyFile}`);
    const keys = { release: publicKey(contentsOf(RELEASE_KEY_FILE)) };
    if (existsSync(SPARE_KEY_FILE))
      keys.spare = publicKey(contentsOf(SPARE_KEY_FILE));
    const which = whichKey(resolve(keyFile), keys);
    if (!which)
      throw new Error(
        "the key opens, but the app trusts another one: its public half is not in src-tauri/",
      );
    console.log(
      `update-key: OK. This is the ${which} key (${keyId(keys[which])}), and its password works.`,
    );
  } catch (error) {
    console.error(`update-key: ${error.message}`);
    process.exit(1);
  }
}
