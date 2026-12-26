// Every document that a document or a comment names must be in the repository
// (#506).
//
//   npm run docs:check     the check's own tests, then the check
//
// It reads the files git knows, not the disk: a document that only one
// computer has does not count. What it looks for:
//
// - a path that starts with `docs/`, in any file, strings included;
// - a name ending in `.md`, in a document or a comment. With a folder it is
//   looked up from the top of the repository and from the file's own folder;
//   without one, a document of that name anywhere will do;
// - a relative link of a Markdown file, from the file's own folder.
//
// It does not look at headings (`#...`), or at files on other sites.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Not read: old releases may name what is gone since, fixtures are made up,
// and this check and its test name missing documents on purpose.
const SKIPPED = [
  /^CHANGELOG\.md$/,
  /^package-lock\.json$/,
  /^crates\/core\/tests\/fixtures\//,
  /^scripts\/check-doc-names(\.test)?\.mjs$/,
];

// Names that are no document of this repository, by the file that has them.
// One that is no longer needed fails the check, so that the list stays short.
export const EXCEPTIONS = {
  // Another project's document.
  ".github/workflows/ci.yml": ["BUILDING.md"],
  ".github/workflows/release.yml": ["BUILDING.md"],
  "scripts/windows-arm-clang.sh": ["BUILDING.md"],
  // An example of a name.
  "changelog.d/README.md": ["128-known-hosts.md"],
  // Files the test makes in a workspace of its own.
  "crates/core/tests/workspace_edit.rs": [
    "docs/old",
    "docs/old/runbook.md",
    "docs/check.py",
  ],
  // Made-up names of files that are no documentation.
  "scripts/docs-only.test.mjs": ["docs/dev/tool.mjs", "docs/images/x.html"],
};

const OWN_PAGES = /https:\/\/github\.com\/ssosa-dev-net\/enodix\/blob\/main\//g;
const URL = /\bhttps?:\/\/[^\s)>"'`]+/g;
const DOCS_PATH = /(?<![\w-]|[\w.*}-]\/)(?:\.\.?\/)*(docs\/[\w./-]*)([<{*$]?)/g;
const MD_NAME = /(?<![\w./>}*$-])((?:[\w.-]+\/)*[\w-][\w.-]*\.md)\b/g;
const MD_LINK =
  /\]\(<?([^()\s<>]+)>?(?:\s+"[^"]*")?\)|\b(?:href|src)="([^"]+)"/g;
// Where a comment starts, in any language used here.
const COMMENT = /\/\/|\/\*|<!--|(?:^|\s)#|^\s*\*/;
// A comment over several lines, and what ends it.
const BLOCKS = [
  ["/*", "*/"],
  ["<!--", "-->"],
  ["<#", "#>"],
];

/** What ends the comment that `line` leaves open, or null. */
function openAfter(line, end) {
  if (end) return line.includes(end) ? null : end;
  for (const [start, close] of BLOCKS) {
    const at = line.lastIndexOf(start);
    if (at >= 0 && !line.includes(close, at + start.length)) return close;
  }
  return null;
}

/** A link's target as a path; one that cannot be decoded stays as it is. */
function decoded(target) {
  try {
    return decodeURI(target);
  } catch {
    return target;
  }
}

/** The names in one file: `{ line, name, places }`, where one of the
 * `places` (paths from the top) must exist, or any file called `name` when
 * `anywhere` is set. */
export function namesIn(file, text) {
  const markdown = file.endsWith(".md");
  const here = posix.dirname(file);
  // Python's docstrings are comments too: all of a `.py` file is read.
  const python = file.endsWith(".py");
  // No comments over several lines there, but globs like `docs/**`.
  const blocks = !/\.(?:ya?ml|sh|toml)$/.test(file);
  let open = null;
  const found = [];
  text.split(/\r?\n/).forEach((raw, index) => {
    const add = (name, places, anywhere = false) =>
      found.push({ line: index + 1, name, places, anywhere });
    const line = raw.replace(OWN_PAGES, "").replace(URL, "");

    for (const [, path, more] of line.matchAll(DOCS_PATH)) {
      // `docs/{page}`, `docs/<name>`: the folder is all that is named.
      const name = more
        ? path.slice(0, path.lastIndexOf("/"))
        : path.replace(/[./-]+$/, "");
      add(name, [name]);
    }

    let prose = line;
    if (markdown) {
      for (const [, link, attribute] of line.matchAll(MD_LINK)) {
        const target = (link ?? attribute).replace(/[#?].*$/, "");
        if (target === "" || /^[a-z][a-z+.-]*:/i.test(target)) continue;
        add(target, [posix.join(here, decoded(target))]);
      }
      // A link's target is checked above, more strictly.
      prose = line.replace(MD_LINK, "]");
    } else {
      const start = open || python ? 0 : line.search(COMMENT);
      if (blocks) open = openAfter(line, open);
      prose = start < 0 ? "" : line.slice(start);
    }
    for (const [, name] of prose.matchAll(MD_NAME)) {
      if (name.startsWith("docs/")) continue;
      add(name, [name, posix.join(here, name)], !name.includes("/"));
    }
  });
  return found;
}

/** The problems of a repository: `files` are the paths git knows, `read`
 * gives a file's text. */
export function check(files, read, exceptions = EXCEPTIONS) {
  const known = new Set();
  const bare = new Set();
  for (const file of files) {
    bare.add(posix.basename(file));
    for (let path = file; path !== "."; path = posix.dirname(path)) {
      known.add(path);
    }
  }
  const exists = ({ name, places, anywhere }) =>
    (anywhere && bare.has(name)) ||
    places.some((place) => known.has(place.replace(/\/$/, "")));

  // A set: a link's text and its target often name the same document.
  const problems = new Set();
  const used = new Set();
  for (const file of files) {
    if (SKIPPED.some((skipped) => skipped.test(file))) continue;
    const text = read(file);
    if (text.includes("\0")) continue;
    for (const found of namesIn(file, text)) {
      if (exists(found)) continue;
      if (exceptions[file]?.includes(found.name)) {
        used.add(`${file} ${found.name}`);
        continue;
      }
      problems.add(
        `${file}:${found.line}: names ${found.name}, which is not in the repository`,
      );
    }
  }
  for (const [file, names] of Object.entries(exceptions)) {
    for (const name of names) {
      if (!used.has(`${file} ${name}`)) {
        problems.add(
          `scripts/check-doc-names.mjs: the exception for ${name} in ${file} is no longer needed`,
        );
      }
    }
  }
  return [...problems];
}

function main() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  // New files that are not added yet count too, deleted ones do not.
  const files = execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  )
    .split("\0")
    .filter((file) => file !== "" && existsSync(join(root, file)));
  const problems = check([...new Set(files)], (file) =>
    readFileSync(join(root, file), "utf8"),
  );
  if (problems.length) {
    for (const problem of problems) console.error(problem);
    console.error(
      "Name a document that is there. A name that is not meant as one goes in EXCEPTIONS of scripts/check-doc-names.mjs.",
    );
    return 1;
  }
  console.log("Every document that is named is in the repository.");
  return 0;
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  process.exit(main());
}
