// Run with `npm run docs:check`.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { docsOnly } from "./docs-only.mjs";

const plain = () => "Some text.\n";

test("documents alone are documentation only", () => {
  const files = [
    "README.md",
    "CONTRIBUTING.md",
    "changelog.d/490-x.md",
    "docs/README.md",
    "docs/guide/sessions.md",
    "docs/dev/releasing.md",
    "docs/images/config-diff.png",
  ];
  assert.equal(docsOnly(files, plain), true);
  for (const file of files) assert.equal(docsOnly([file], plain), true, file);
});

test("one other file among them asks for everything", () => {
  for (const file of [
    "src/App.svelte",
    "crates/core/src/lib.rs",
    "package-lock.json",
    ".github/workflows/ci.yml",
    "scripts/docs-only.mjs",
    "docs/demo-workspace/Europe/London/_folder.yaml",
    "docs/dev/tool.mjs",
    "docs/images/x.html",
    "crates/core/tests/fixtures/notes.md",
    "src/README.md",
    // Windows cannot check this name out.
    "changelog.d/490-a:b.md",
    // The same file as another there.
    "changelog.d/490-B.md",
    // Read by the build of the wheel, and by the release workflow.
    "python/README.md",
    "CHANGELOG.md",
    "LICENSE",
  ])
    assert.equal(docsOnly(["README.md", file], plain), false, file);
});

test("no changed file at all is unclear, so everything runs", () => {
  assert.equal(docsOnly([], plain), false);
});

test("a page that names the app's identifier is read by a test", () => {
  const text = () => String.raw`In %APPDATA%\dev.enodix.old\logs.`;
  assert.equal(docsOnly(["docs/guide/files.md"], text), false);
});

test("a page that is gone is documentation too", () => {
  assert.equal(
    docsOnly(["docs/guide/files.md"], () => null),
    true,
  );
});

test("a page the tests read by its name asks for everything", () => {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const tracked = execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    encoding: "utf8",
  }).split("\0");
  const known = new Set(tracked);
  const pages = new Set([
    // Named in a list there, not by a path this could find.
    "docs/trust.md",
    "docs/guide/install.md",
    "docs/guide/linux.md",
  ]);
  const path =
    /(?:join\(|include_str!\()\s*"((?:\.\.\/)*)((?:docs|changelog\.d)\/[^"]+|[A-Z_]+\.md)"/g;
  for (const file of tracked.filter((name) => name.endsWith(".rs"))) {
    const text = readFileSync(join(root, file), "utf8");
    for (const [, , page] of text.matchAll(path))
      if (known.has(page)) pages.add(page);
  }
  assert.ok(pages.has("docs/guide/policy.md"), "the search finds nothing");
  for (const page of pages) assert.equal(docsOnly([page], plain), false, page);
});
