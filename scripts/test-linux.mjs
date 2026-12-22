// Runs the checks of everything below the window on Linux (#56):
//
//   npm run test:linux
//
// clippy (warnings are errors) and the tests of the core and the headless
// binary, then the Python bridge's suite (scripts/test-python.mjs). The
// window (`src-tauri`) is left out: it needs WebKitGTK, and the interface
// is checked on Windows.
//
// On Linux it runs in place. On Windows it runs in WSL: the working tree
// (as .gitignore leaves it: no target/, no keys) is copied with rsync into
// the distribution's own file system (ENODIX_WSL_DIR, default
// ~/enodix-linux-check; building on /mnt is slow and would put a Linux
// target/ into the checkout), and the checks run there. ENODIX_WSL_DISTRO
// picks the distribution (default: WSL's default one). The distribution
// needs rustup's Rust, build-essential, pkg-config, libudev-dev, rsync,
// python3 with venv and Node.js: see docs/dev/linux.md.

import { spawnSync } from "node:child_process";

import { quoted, ROOT, syncIntoWsl, wsl, WSL_FOLDER } from "./wsl.mjs";

const CRATES = ["-p", "enodix-core", "-p", "enodix-cli"];
// The keychain tests need a Secret Service (#97): with gnome-keyring-daemon
// installed (ENODIX_GNOME_KEYRING names another one), the tests run in a
// session bus of their own with a keyring of their own, unlocked with a
// throwaway password, and must find it (the locked keyring test locks it
// and unlocks it again with that password); without it they say they were
// skipped.
// The locked keyring test (keychain_locked) locks the keyring the others
// share, and nextest runs test binaries side by side, so it runs alone, last.
const TESTS =
  `cargo nextest run ${CRATES.join(" ")} -E "not binary(keychain_locked)" && ` +
  `cargo nextest run -p enodix-core --test keychain_locked`;
const KEYRING = '"${ENODIX_GNOME_KEYRING:-gnome-keyring-daemon}"';
const WITH_KEYRING =
  `if command -v ${KEYRING} >/dev/null && command -v dbus-run-session >/dev/null; then ` +
  `XDG_DATA_HOME="$(mktemp -d)" ENODIX_REQUIRE_KEYCHAIN=1 ENODIX_TEST_KEYRING_PASSWORD=throwaway ` +
  `dbus-run-session -- sh -c ` +
  `'echo -n throwaway | ${KEYRING} --unlock --components=secrets >/dev/null && ${TESTS}'; ` +
  `else echo "test:linux: no gnome-keyring-daemon: the keychain tests are skipped"; ${TESTS}; fi`;
// Each check is a shell of its own, on both systems, and fails when that
// shell does. Never joined into one line under `set -e`, which passes over a
// command that fails before the last of an `A && B` list, such as TESTS
// without a keyring (#471).
const CHECKS = [
  `cargo clippy ${CRATES.join(" ")} --all-targets -- -D warnings`,
  WITH_KEYRING,
  "node scripts/test-python.mjs",
];

function fail(message) {
  console.error(`test:linux: ${message}`);
  process.exit(1);
}

function run(command, args, options = {}) {
  const done = spawnSync(command, args, { stdio: "inherit", ...options });
  if (done.error) fail(`cannot run ${command}: ${done.error.message}`);
  if (done.status !== 0) fail(`${[command, ...args].join(" ")} failed`);
}

if (process.platform === "linux") {
  for (const check of CHECKS) run("sh", ["-c", check], { cwd: ROOT });
} else if (process.platform === "win32") {
  syncIntoWsl((message) => console.log(`test:linux: ${message}`), fail);
  for (const check of CHECKS)
    wsl(`cd ${WSL_FOLDER} && sh -c ${quoted(check)}`, fail);
} else {
  fail(`not written for ${process.platform} yet`);
}
console.log("test:linux: every check passed");
