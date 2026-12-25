// `linux-packages.mjs` with the real tools and a throwaway key (#174): small
// packages of each architecture are signed, put in the repositories, and read
// back by apt and dnf themselves. Linux only. A computer without the tools
// skips it, unless ENODIX_REQUIRE_PACKAGE_TOOLS is set (CI).

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";

import {
  PUBLIC_KEY,
  readPublicKey,
  repositories,
  sign,
} from "./linux-packages.mjs";

const TOOLS = [
  "gpg",
  "gpgv",
  "rpmsign",
  "rpmbuild",
  "dpkg-deb",
  "apt-get",
  "apt-ftparchive",
  "createrepo_c",
  "dnf",
];
const missing = TOOLS.filter((tool) => spawnSync("which", [tool]).status !== 0);
const skip =
  missing.length > 0 && !process.env.ENODIX_REQUIRE_PACKAGE_TOOLS
    ? `needs ${missing.join(", ")}`
    : false;

const PASSWORD = "throwaway password";
const ADDRESS = "https://example.invalid/enodix/";

let folder;
let ours;
let another;
let unsigned;

function run(program, args, options = {}) {
  const result = spawnSync(program, args, {
    encoding: "utf8",
    ...options,
    env: { ...process.env, LC_ALL: "C", ...options.env },
  });
  return {
    ok: result.status === 0,
    said: `${result.stdout}${result.stderr}${result.error ?? ""}`,
    stdout: result.stdout,
  };
}

function must(program, args, options) {
  const result = run(program, args, options);
  assert.ok(result.ok, `${program}: ${result.said}`);
  return result.stdout;
}

/** A key pair as the maintainer makes it (docs/dev/linux-repositories.md). */
function makeKey(name) {
  const home = join(folder, name);
  mkdirSync(home, { mode: 0o700 });
  const gpg = (...args) =>
    must("gpg", [
      "--homedir",
      home,
      "--batch",
      "--pinentry-mode",
      "loopback",
      "--passphrase",
      PASSWORD,
      ...args,
    ]);
  gpg("--quick-generate-key", `throwaway ${name}`, "rsa3072", "sign", "never");
  const publicKey = join(folder, `${name}.asc`);
  writeFileSync(publicKey, gpg("--armor", "--export"));
  const secret = gpg("--armor", "--export-secret-keys");
  run("gpgconf", ["--homedir", home, "--kill", "all"]);
  return {
    publicKey,
    secret,
    env: { LINUX_SIGNING_KEY: secret, LINUX_SIGNING_KEY_PASSWORD: PASSWORD },
  };
}

function makeDeb(arch, version, out) {
  const tree = join(folder, `deb-${arch}-${version}`);
  mkdirSync(join(tree, "DEBIAN"), { recursive: true });
  writeFileSync(
    join(tree, "DEBIAN", "control"),
    `Package: enodix\nVersion: ${version}\nArchitecture: ${arch}\nMaintainer: Test\nDescription: Test\n`,
  );
  must("dpkg-deb", [
    "--root-owner-group",
    "--build",
    tree,
    join(out, `enodix_${version}_${arch}.deb`),
  ]);
}

function makeRpm(arch, version, out) {
  const top = join(folder, `rpm-${arch}-${version}`);
  mkdirSync(top);
  const spec = join(top, "enodix.spec");
  writeFileSync(
    spec,
    `Name: enodix\nVersion: ${version}\nRelease: 1\nSummary: Test\nLicense: Test\n%description\nTest\n%files\n`,
  );
  must("rpmbuild", [
    "-bb",
    "--target",
    `${arch}-linux`,
    "--define",
    `_topdir ${top}`,
    "--define",
    `_rpmdir ${out}`,
    "--define",
    "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm",
    spec,
  ]);
}

/** A copy of the unsigned packages, for one test to change. */
function packages(name) {
  const copy = join(folder, name);
  cpSync(unsigned, copy, { recursive: true });
  return copy;
}

const contents = (at) =>
  Object.fromEntries(
    readdirSync(at).map((name) => [
      name,
      readFileSync(join(at, name)).toString("base64"),
    ]),
  );

before(() => {
  if (skip) return;
  folder = mkdtempSync(join(tmpdir(), "linux-test-"));
  ours = makeKey("ours");
  another = makeKey("another");
  unsigned = join(folder, "unsigned");
  mkdirSync(unsigned);
  for (const arch of ["amd64", "arm64"]) makeDeb(arch, "1.2.3", unsigned);
  for (const arch of ["x86_64", "aarch64"]) makeRpm(arch, "1.2.3", unsigned);
  writeFileSync(join(unsigned, "enodix_1.2.3_amd64.AppImage"), "an AppImage");
});

after(() => {
  if (folder) rmSync(folder, { recursive: true, force: true });
});

test("the key in the repository, if there is one, is one public key", (t) => {
  if (!existsSync(PUBLIC_KEY)) return t.skip("no key yet");
  readPublicKey(PUBLIC_KEY);
});

test("without a key nothing changes", { skip }, () => {
  const at = packages("no-key");
  const was = contents(at);
  assert.equal(sign([at], { publicKey: join(folder, "none.asc") }), false);
  assert.deepEqual(contents(at), was);
});

test("a key that cannot sign stops the release", { skip }, () => {
  const at = packages("bad-keys");
  const was = contents(at);
  const { publicKey } = ours;
  assert.throws(() => sign([at], { publicKey, env: {} }), /is not set/);
  assert.throws(
    () => sign([at], { publicKey, env: another.env }),
    /not the private half/,
  );
  assert.throws(
    () =>
      sign([at], {
        publicKey,
        env: { ...ours.env, LINUX_SIGNING_KEY_PASSWORD: "wrong" },
      }),
    /failed/,
  );
  assert.deepEqual(contents(at), was);
});

test("a private key in the public file is refused", { skip }, () => {
  const file = join(folder, "oops.asc");
  writeFileSync(file, ours.secret);
  assert.throws(() => readPublicKey(file), /holds a PRIVATE key/);
});

test("two keys in the public file are refused", { skip }, () => {
  const file = join(folder, "two.asc");
  writeFileSync(
    file,
    readFileSync(ours.publicKey, "utf8") +
      readFileSync(another.publicKey, "utf8"),
  );
  assert.throws(() => readPublicKey(file), /holds 2 public keys/);
});

test(
  "the repositories take only packages signed with the key",
  { skip },
  () => {
    const { publicKey, env } = ours;
    const site = join(folder, "refused");
    const refuses = (at, why) => {
      assert.throws(
        () => repositories(at, site, ADDRESS, "1.2.3", { publicKey, env }),
        why,
      );
      assert.equal(existsSync(site), false);
    };
    const at = packages("refused-packages");
    refuses(at, /gpgv failed/);

    // The .deb files signed, the .rpm files not.
    sign([at], { publicKey, env });
    const rpm = "enodix-1.2.3-1.x86_64.rpm";
    cpSync(join(unsigned, rpm), join(at, rpm));
    refuses(at, /not signed/);

    // Signed with another key.
    const other = packages("other-packages");
    sign([other], another);
    cpSync(join(other, rpm), join(at, rpm));
    refuses(at, /rpmkeys failed/);

    // Changed after it was signed.
    sign([at], { publicKey, env: env });
    appendFileSync(join(at, "enodix_1.2.3_arm64.deb"), "x");
    refuses(at, /gpgv failed/);
  },
);

test(
  "signed packages that are not the ones asked for are refused",
  {
    skip,
  },
  () => {
    const { publicKey, env } = ours;
    const site = join(folder, "not-these");
    const refuses = (at, version, why) => {
      assert.throws(
        () => repositories(at, site, ADDRESS, version, { publicKey, env }),
        why,
      );
      assert.equal(existsSync(site), false);
    };
    const at = packages("not-these-packages");
    sign([at], { publicKey, env });

    // An older release's, all of them.
    refuses(at, "2.0.0", /is enodix 1\.2\.3 amd64, not enodix 2\.0\.0 amd64/);

    // The .rpm files under each other's names.
    const [x64, arm64] = ["x86_64", "aarch64"].map((arch) =>
      join(at, `enodix-1.2.3-1.${arch}.rpm`),
    );
    const kept = join(folder, "kept.rpm");
    cpSync(x64, kept);
    cpSync(arm64, x64);
    cpSync(kept, arm64);
    refuses(at, "1.2.3", /x86_64\.rpm is enodix 1\.2\.3 aarch64/);
  },
);

/** The site with its address changed to the folder it is in, which apt and
 * dnf read like a web site. */
function served(site) {
  for (const name of ["enodix.sources", "enodix.repo"]) {
    const file = join(site, name);
    const text = readFileSync(file, "utf8");
    assert.ok(text.includes(ADDRESS));
    writeFileSync(file, text.replaceAll(ADDRESS, `file://${site}/`));
  }
}

function apt(site, arch) {
  const root = mkdtempSync(join(folder, "apt-"));
  for (const path of ["lists/partial", "archives/partial", "parts", "none"]) {
    mkdirSync(join(root, path), { recursive: true });
  }
  cpSync(join(site, "enodix.sources"), join(root, "parts", "enodix.sources"));
  writeFileSync(join(root, "status"), "");
  const options = {
    "APT::Architecture": arch,
    "APT::Architectures": arch,
    "APT::Sandbox::User": "",
    "Dir::Etc::sourcelist": "/dev/null",
    "Dir::Etc::sourceparts": join(root, "parts"),
    "Dir::Etc::trusted": "/dev/null",
    "Dir::Etc::trustedparts": join(root, "none"),
    "Dir::State::lists": join(root, "lists"),
    "Dir::State::status": join(root, "status"),
    "Dir::Cache": root,
    "Dir::Cache::archives": join(root, "archives"),
    "APT::Update::Error-Mode": "any",
  };
  const args = Object.entries(options).flatMap(([name, value]) => [
    "-o",
    `${name}=${value}`,
  ]);
  return (...command) => run("apt-get", [...args, ...command], { cwd: root });
}

function dnf(site, arch) {
  const root = mkdtempSync(join(folder, "dnf-"));
  mkdirSync(join(root, "repos"));
  cpSync(join(site, "enodix.repo"), join(root, "repos", "enodix.repo"));
  const config = join(root, "dnf.conf");
  writeFileSync(config, "[main]\n");
  return (...command) =>
    run("dnf", [
      "--config",
      config,
      "--installroot",
      join(root, "installed"),
      `--setopt=reposdir=${join(root, "repos")}`,
      `--setopt=cachedir=${join(root, "cache")}`,
      `--setopt=logdir=${root}`,
      `--setopt=persistdir=${join(root, "state")}`,
      "--releasever=1",
      `--forcearch=${arch}`,
      "--assumeyes",
      ...command,
    ]);
}

test(
  "apt and dnf read the repositories, and refuse changed ones",
  {
    skip,
  },
  () => {
    const { publicKey, env } = ours;
    const at = packages("signed");
    assert.equal(sign([at], { publicKey, env }), true);
    assert.deepEqual(
      readdirSync(at).filter((name) => name.endsWith(".asc")),
      [
        "enodix_1.2.3_amd64.AppImage.asc",
        "enodix_1.2.3_amd64.deb.asc",
        "enodix_1.2.3_arm64.deb.asc",
      ],
    );
    const site = join(folder, "site");
    assert.equal(
      repositories(at, site, ADDRESS, "1.2.3", { publicKey, env }),
      readPublicKey(publicKey).fingerprint,
    );
    assert.equal(run("grep", ["-rl", "PRIVATE KEY", site]).stdout, "");
    served(site);

    for (const arch of ["amd64", "arm64"]) {
      const get = apt(site, arch);
      const update = get("update");
      assert.ok(update.ok, update.said);
      const plan = get("install", "--simulate", "enodix");
      assert.match(plan.said, new RegExp(`Inst enodix \\(1\\.2\\.3 .*${arch}`));
    }
    for (const arch of ["x86_64", "aarch64"]) {
      const list = dnf(site, arch)("repoquery", "enodix");
      assert.ok(list.ok, list.said);
      assert.match(list.stdout, new RegExp(`enodix-0:1\\.2\\.3-1\\.${arch}`));
    }

    // Signed with another key than the one the user's files name.
    const forged = join(folder, "forged");
    const theirs = packages("theirs");
    sign([theirs], another);
    repositories(theirs, forged, ADDRESS, "1.2.3", another);
    for (const name of ["enodix.sources", "enodix.repo", "enodix.asc"]) {
      cpSync(join(site, name), join(forged, name));
      const text = readFileSync(join(forged, name), "utf8");
      writeFileSync(join(forged, name), text.replaceAll(site, forged));
    }
    const forgedApt = apt(forged, "amd64")("update");
    assert.equal(forgedApt.ok, false, forgedApt.said);
    assert.match(forgedApt.said, /NO_PUBKEY|not signed|signature/i);
    const forgedDnf = dnf(forged, "x86_64")("repoquery", "enodix");
    assert.equal(forgedDnf.ok, false, forgedDnf.said);

    // Lists changed after they were signed.
    const lists = join(site, "deb", "dists", "stable", "main", "binary-amd64");
    for (const name of ["Packages", "Packages.gz"]) {
      writeFileSync(join(lists, name), "changed");
    }
    assert.equal(apt(site, "amd64")("update").ok, false);
    appendFileSync(join(site, "rpm", "x86_64", "repodata", "repomd.xml"), "\n");
    assert.equal(dnf(site, "x86_64")("repoquery", "enodix").ok, false);
  },
);
