// Signs the Linux packages of a release, and builds the apt and dnf
// repositories people install them from (#174, docs/dev/linux-repositories.md).
//
//   node scripts/linux-packages.mjs check
//   node scripts/linux-packages.mjs sign <folder>...
//   node scripts/linux-packages.mjs repositories <folder> <site> <https address> <version>
//
// One file turns all of it on: the public half of the signing key, in
// `src-tauri/linux-packages-key.asc`. Without it, `check` and `sign` change
// nothing and end well, and a release is made unsigned; the workflows do not
// call `repositories` then.
//
// `check` looks only at that file: one public key, never a private one.
// `sign` puts a signature inside each .rpm of the folders and writes one
// beside each .deb and .AppImage (`<file>.asc`), then checks them all.
// `repositories` takes a release's signed .deb and .rpm files and writes the
// web site: `deb/` (apt), `rpm/<architecture>/` (dnf, zypper), the public
// key, and the two files that add the repositories to a computer. It checks
// each package's signature first. Nothing here uploads anything.
//
// The last two sign, so they need the private half:
//
//   LINUX_SIGNING_KEY           the private key, as gpg exports it (armored)
//   LINUX_SIGNING_KEY_PASSWORD  its password
//
// It is used from a folder of its own, removed at the end, never the user's
// keyring. Runs on Linux: gpg, gpgv, rpm, and for the repositories
// apt-ftparchive (apt-utils), dpkg-deb and createrepo_c.

import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

import { ARCHITECTURES } from "./release-files.mjs";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
export const PUBLIC_KEY = join(ROOT, "src-tauri", "linux-packages-key.asc");

const PRODUCT = JSON.parse(
  readFileSync(join(ROOT, "src-tauri", "tauri.conf.json"), "utf8"),
).productName;

/** Runs a program; returns what it printed. Throws with its errors when it
 * fails. The signing key's variables are not handed on. */
function run(program, args, { cwd, env = {}, input } = {}) {
  const {
    LINUX_SIGNING_KEY: _key,
    LINUX_SIGNING_KEY_PASSWORD: _password,
    ...rest
  } = process.env;
  const result = spawnSync(program, args, {
    cwd,
    input,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    env: { ...rest, LC_ALL: "C", ...env },
  });
  if (result.error) throw new Error(`${program}: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(
      `${program} failed (${result.status}):\n${result.stdout}${result.stderr}`,
    );
  }
  return result.stdout;
}

/** The fingerprints of the primary keys `gpg --with-colons` listed. */
function fingerprints(listing, record) {
  const lines = listing.split("\n").map((line) => line.split(":"));
  return lines.flatMap((fields, i) =>
    fields[0] === record
      ? [lines.slice(i).find((next) => next[0] === "fpr")[9]]
      : [],
  );
}

/** Reads the public key: its text and fingerprint. Throws unless the file
 * holds one public key and nothing private. */
export function readPublicKey(file) {
  const text = readFileSync(file, "utf8");
  // Never go on with a private key here, encrypted or not: the file is public.
  if (/PRIVATE KEY/.test(text)) {
    throw new Error(
      `${file} holds a PRIVATE key. Take it out at once; if it was pushed, make a new key (docs/dev/linux-repositories.md)`,
    );
  }
  const home = mkdtempSync(join(tmpdir(), "linux-key-"));
  try {
    const listing = run("gpg", [
      "--homedir",
      home,
      "--batch",
      "--with-colons",
      "--show-keys",
      file,
    ]);
    if (/^(sec|ssb):/m.test(listing)) {
      throw new Error(`${file} holds a PRIVATE key`);
    }
    const found = fingerprints(listing, "pub");
    if (found.length !== 1) {
      throw new Error(`${file} holds ${found.length} public keys, not one`);
    }
    return { file, text: text.trim(), fingerprint: found[0] };
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}

/** Calls `work` with what checks signatures against `key` alone. */
function withChecks(key, work) {
  const home = mkdtempSync(join(tmpdir(), "linux-check-"));
  try {
    const keyring = join(home, "key.gpg");
    run("gpg", [
      "--homedir",
      home,
      "--batch",
      "--output",
      keyring,
      "--dearmor",
      key.file,
    ]);
    const rpmdb = join(home, "rpm");
    mkdirSync(rpmdb);
    run("rpmkeys", ["--dbpath", rpmdb, "--import", key.file]);
    return work({
      /** A signature beside a file, or (without `file`) around its text. */
      detached(signature, file) {
        run("gpgv", ["--keyring", keyring, signature, ...(file ? [file] : [])]);
      },
      rpm(file) {
        // An unsigned package passes with "digests OK" alone.
        const said = run("rpmkeys", ["--dbpath", rpmdb, "--checksig", file]);
        if (!/: digests signatures OK\s*$/.test(said)) {
          throw new Error(`${basename(file)} is not signed: ${said.trim()}`);
        }
      },
    });
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}

/** Calls `work` with what signs, from a keyring that holds only the private
 * key of the environment. Throws unless it is the other half of `key`. */
function withSigner(key, env, work) {
  const secret = env.LINUX_SIGNING_KEY?.trim();
  const password = env.LINUX_SIGNING_KEY_PASSWORD?.replace(/[\r\n]+$/, "");
  if (!secret || !password) {
    throw new Error(
      `${basename(key.file)} is there, so the Linux packages must be signed, but LINUX_SIGNING_KEY or LINUX_SIGNING_KEY_PASSWORD is not set (docs/dev/linux-repositories.md)`,
    );
  }
  const home = mkdtempSync(join(tmpdir(), "linux-sign-"));
  const passwordFile = join(home, "password");
  const unattended = [
    "--batch",
    // Signing again replaces the signature.
    "--yes",
    "--pinentry-mode",
    "loopback",
    "--passphrase-file",
    passwordFile,
  ];
  const gpg = (args, options) =>
    run("gpg", ["--homedir", home, ...unattended, ...args], options);
  try {
    writeFileSync(passwordFile, password, { mode: 0o600 });
    gpg(["--import"], { input: `${secret}\n` });
    const held = fingerprints(
      gpg(["--with-colons", "--list-secret-keys"]),
      "sec",
    );
    if (held.length !== 1 || held[0] !== key.fingerprint) {
      throw new Error(
        `LINUX_SIGNING_KEY is ${held.join(", ") || "no private key"}, not the private half of ${basename(key.file)} (${key.fingerprint})`,
      );
    }
    const user = ["--local-user", key.fingerprint, "--digest-algo", "SHA512"];
    return work({
      beside(file, signature) {
        gpg([...user, "--armor", "--output", signature, "--detach-sign", file]);
      },
      around(file, signed) {
        gpg([...user, "--output", signed, "--clear-sign", file]);
      },
      rpm(file) {
        run("rpmsign", [
          "--define",
          `_gpg_name ${key.fingerprint}`,
          "--define",
          `_gpg_path ${home}`,
          "--define",
          "_gpg_digest_algo sha256",
          "--define",
          `_gpg_sign_cmd_extra_args ${unattended.join(" ")}`,
          "--addsign",
          file,
        ]);
      },
    });
  } finally {
    spawnSync("gpgconf", ["--homedir", home, "--kill", "all"]);
    rmSync(home, { recursive: true, force: true });
  }
}

const filesOf = (folder, ending) =>
  readdirSync(folder)
    .filter((name) => name.endsWith(ending))
    .sort()
    .map((name) => join(folder, name));

/** Signs the packages in `folders`. Returns false, with nothing touched,
 * when there is no public key. */
export function sign(folders, { publicKey = PUBLIC_KEY, env } = {}) {
  if (!existsSync(publicKey)) return false;
  const key = readPublicKey(publicKey);
  const rpms = folders.flatMap((folder) => filesOf(folder, ".rpm"));
  const others = folders.flatMap((folder) => [
    ...filesOf(folder, ".deb"),
    ...filesOf(folder, ".AppImage"),
  ]);
  if (rpms.length + others.length === 0) {
    throw new Error(`no Linux package in ${folders.join(", ")}`);
  }
  withSigner(key, env ?? process.env, (signer) => {
    rpms.forEach(signer.rpm);
    others.forEach((file) => signer.beside(file, `${file}.asc`));
  });
  withChecks(key, (check) => {
    rpms.forEach(check.rpm);
    others.forEach((file) => check.detached(`${file}.asc`, file));
  });
  return true;
}

/** apt's file for `/etc/apt/sources.list.d/`, with the key in it. */
function aptSource(url, key) {
  const lines = key.text.split(/\r?\n/).map((line) => ` ${line || "."}`);
  return `Types: deb
URIs: ${url}deb/
Suites: stable
Components: main
Architectures: ${Object.values(ARCHITECTURES)
    .map((arch) => arch.deb)
    .join(" ")}
Signed-By:
${lines.join("\n")}
`;
}

/** dnf's and zypper's file for `/etc/yum.repos.d/`. Both the packages and
 * the list of them are checked. */
function rpmSource(url) {
  return `[${PRODUCT}]
name=${PRODUCT}
baseurl=${url}rpm/$basearch/
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=${url}${PRODUCT}.asc
`;
}

/** Builds the web site of both repositories in `site` (made new) from the
 * signed packages of `version` in `folder`, one per architecture. */
export function repositories(
  folder,
  site,
  address,
  version,
  { publicKey = PUBLIC_KEY, env } = {},
) {
  const url = address.endsWith("/") ? address : `${address}/`;
  if (!/^https:\/\/[\w.:/-]+$/.test(url)) {
    throw new Error(`not an https address: ${address}`);
  }
  if (existsSync(site)) throw new Error(`${site} is already there`);
  const key = readPublicKey(publicKey);
  const architectures = Object.values(ARCHITECTURES);
  const one = (ending) => {
    const found = filesOf(folder, ending);
    if (found.length !== 1) {
      throw new Error(`${found.length} packages *${ending}, not one`);
    }
    return found[0];
  };
  const debs = architectures.map((arch) => one(`_${arch.deb}.deb`));
  const rpms = architectures.map((arch) => one(`.${arch.rpm}.rpm`));
  withChecks(key, (check) => {
    debs.forEach((file) => check.detached(`${file}.asc`, file));
    rpms.forEach(check.rpm);
  });

  // What each file says it is inside: a signature proves who made a package,
  // not that it is this one (an old release's is signed as well).
  architectures.forEach((arch, i) => {
    const field = (name) => run("dpkg-deb", ["--field", debs[i], name]).trim();
    const inRpm = run("rpm", [
      "--query",
      "--nosignature",
      "--queryformat",
      "%{NAME} %{VERSION} %{ARCH}",
      "--package",
      rpms[i],
    ]);
    const inDeb = `${field("Package")} ${field("Version")} ${field("Architecture")}`;
    for (const [file, is, wanted] of [
      [debs[i], inDeb, `${PRODUCT} ${version} ${arch.deb}`],
      [rpms[i], inRpm, `${PRODUCT} ${version} ${arch.rpm}`],
    ]) {
      if (is !== wanted) {
        throw new Error(`${basename(file)} is ${is}, not ${wanted}`);
      }
    }
  });

  // apt: the packages in a pool, a list per architecture, and a Release file
  // with the digests of the lists.
  const deb = join(site, "deb");
  mkdirSync(join(deb, "pool"), { recursive: true });
  for (const file of debs)
    copyFileSync(file, join(deb, "pool", basename(file)));
  const stable = join(deb, "dists", "stable");
  for (const { deb: arch } of architectures) {
    const list = run("apt-ftparchive", ["--arch", arch, "packages", "pool"], {
      cwd: deb,
    });
    if (!list.includes(`Architecture: ${arch}\n`)) {
      throw new Error(`no ${arch} package in apt's list`);
    }
    const lists = join(stable, "main", `binary-${arch}`);
    mkdirSync(lists, { recursive: true });
    writeFileSync(join(lists, "Packages"), list);
    writeFileSync(join(lists, "Packages.gz"), gzipSync(list));
  }
  const fields = {
    Origin: PRODUCT,
    Label: PRODUCT,
    Suite: "stable",
    Codename: "stable",
    Components: "main",
    Architectures: architectures.map((arch) => arch.deb).join(" "),
  };
  const release = run("apt-ftparchive", [
    ...Object.entries(fields).flatMap(([name, value]) => [
      "-o",
      `APT::FTPArchive::Release::${name}=${value}`,
    ]),
    "release",
    stable,
  ]);
  writeFileSync(join(stable, "Release"), release);

  // dnf and zypper: a repository per architecture.
  const repomds = architectures.map((arch, i) => {
    const own = join(site, "rpm", arch.rpm);
    mkdirSync(own, { recursive: true });
    copyFileSync(rpms[i], join(own, basename(rpms[i])));
    run("createrepo_c", ["--quiet", own]);
    return join(own, "repodata", "repomd.xml");
  });

  withSigner(key, env ?? process.env, (signer) => {
    signer.around(join(stable, "Release"), join(stable, "InRelease"));
    signer.beside(join(stable, "Release"), join(stable, "Release.gpg"));
    repomds.forEach((file) => signer.beside(file, `${file}.asc`));
  });
  withChecks(key, (check) => {
    check.detached(join(stable, "InRelease"));
    check.detached(join(stable, "Release.gpg"), join(stable, "Release"));
    repomds.forEach((file) => check.detached(`${file}.asc`, file));
  });

  // zypper looks for the key beside the list.
  for (const file of repomds) writeFileSync(`${file}.key`, `${key.text}\n`);
  writeFileSync(join(site, `${PRODUCT}.asc`), `${key.text}\n`);
  writeFileSync(join(site, `${PRODUCT}.sources`), aptSource(url, key));
  writeFileSync(join(site, `${PRODUCT}.repo`), rpmSource(url));
  writeFileSync(
    join(site, "index.html"),
    `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>${PRODUCT} for Linux</title>
<p>The apt and dnf repositories of ${PRODUCT}, version ${version}.
<p><a href="${PRODUCT}.sources">For apt</a>,
<a href="${PRODUCT}.repo">for dnf and zypper</a>,
<a href="${PRODUCT}.asc">the signing key</a>:
<code>${key.fingerprint}</code>
</html>
`,
  );
  return key.fingerprint;
}

function main([command, ...args]) {
  if (command === "check" && args.length === 0) {
    console.log(
      existsSync(PUBLIC_KEY)
        ? `the Linux packages are signed with ${readPublicKey(PUBLIC_KEY).fingerprint}`
        : "no signing key for the Linux packages yet: they are released unsigned",
    );
  } else if (command === "sign" && args.length > 0) {
    console.log(
      sign(args)
        ? `signed the packages in ${args.join(", ")}`
        : "no signing key for the Linux packages yet: left as they are",
    );
  } else if (command === "repositories" && args.length === 4) {
    const fingerprint = repositories(...args);
    console.log(`wrote the repositories of ${args[3]}, key ${fingerprint}`);
  } else {
    console.error(
      "usage: node scripts/linux-packages.mjs check | sign <folder>... | repositories <folder> <site> <https address> <version>",
    );
    process.exit(2);
  }
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
