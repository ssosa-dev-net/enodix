// Does a pull request change documentation only (#490)?
//
//   node scripts/docs-only.mjs     prints docs_only=true or docs_only=false
//
// For ci.yml, which then runs the checks of the documents and leaves out the
// build and the tests. It runs on the merge GitHub makes of a pull request and
// compares it with the branch it goes into. The list names what is
// documentation, so a new kind of file, and anything unclear, gets every
// check. A push to `main` always does (ci.yml does not ask then).
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Plain names only: another could be one that Windows cannot check out.
const DOCUMENTS = [
  /^(README|ROADMAP|CONTRIBUTING|SECURITY|CODE_OF_CONDUCT)\.md$/,
  /^changelog\.d\/[\w.-]+\.md$/,
  /^docs\/(dev\/|guide\/)?[\w.-]+\.md$/,
  /^docs\/images\/[\w.-]+\.(png|gif|svg)$/,
];

// Pages the Rust tests read: `the_docs_name_the_identifier`
// (crates/cli/tests/credentials.rs) and `every_setting_is_documented_and_tested`
// (crates/core/tests/policy.rs).
const READ_BY_TESTS = [
  "docs/trust.md",
  "docs/guide/install.md",
  "docs/guide/linux.md",
  "docs/guide/policy.md",
];

// The first of those tests also looks for data folders under a former name of
// the app, in every page.
const APP_IDENTIFIER = "dev.enodix";

/** Whether the tests have nothing to say about a change of these `files`;
 * `read` gives a file's new text, or null for one that is gone. */
export function docsOnly(files, read) {
  return (
    files.length > 0 &&
    files.every(
      (file) =>
        DOCUMENTS.some((document) => document.test(file)) &&
        !READ_BY_TESTS.includes(file) &&
        !(file.endsWith(".md") && read(file)?.includes(APP_IDENTIFIER)),
    )
  );
}

function main() {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" });
  // A merge has two parents, the first is the branch it goes into.
  const parents = git("rev-list", "--parents", "-n", "1", "HEAD")
    .trim()
    .split(" ")
    .slice(1);
  if (parents.length !== 2) throw new Error("HEAD is not a merge");
  // Without renames: a file moved away from the code counts as gone there.
  const files = git(
    "diff",
    "--name-only",
    "--no-renames",
    "-z",
    "HEAD^1",
    "HEAD",
  )
    .split("\0")
    .filter(Boolean);
  const read = (file) => {
    const path = join(root, file);
    return existsSync(path) ? readFileSync(path, "utf8") : null;
  };
  console.log(`docs_only=${docsOnly(files, read)}`);
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main();
