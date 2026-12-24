// Tests of the check for named documents (scripts/check-doc-names.mjs):
// `npm run docs:check`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { check } from "./check-doc-names.mjs";

/** The problems of a repository that holds `files` (path to text). */
function problems(files, exceptions = {}) {
  return check(Object.keys(files), (file) => files[file], exceptions);
}

const DOCS = {
  "README.md": "",
  "docs/trust.md": "",
  "docs/guide/linux.md": "",
};

test("a missing document is named with its file and line", () => {
  assert.deepEqual(
    problems({
      ...DOCS,
      "a.rs": "fn a() {}\n// See docs/agents/areas/x.md.\n",
    }),
    ["a.rs:2: names docs/agents/areas/x.md, which is not in the repository"],
  );
});

test("a docs/ path is looked for in strings and comments of any file", () => {
  for (const text of ['"see docs/linux.md"', "# docs/linux.md", "docs/old/"]) {
    assert.equal(problems({ ...DOCS, "ci.yml": text }).length, 1, text);
  }
  for (const text of ["docs/guide/linux.md.", "/docs/", "docs/{page}"]) {
    assert.deepEqual(problems({ ...DOCS, "ci.yml": text }), [], text);
  }
});

test("a name without a folder counts in comments and documents only", () => {
  assert.equal(problems({ ...DOCS, "a.rs": "//! (CLAUDE.md: x)" }).length, 1);
  assert.equal(problems({ ...DOCS, "a.yml": "x: 1 # testing.md" }).length, 1);
  assert.equal(problems({ ...DOCS, "b.md": "See `CLAUDE.md`." }).length, 1);
  assert.deepEqual(problems({ ...DOCS, "a.rs": 'write("notes.md");' }), []);
  assert.deepEqual(problems({ ...DOCS, "a.rs": "// see linux.md" }), []);
});

test("comments over several lines and docstrings are read", () => {
  const block = "/* one\n   see gone.md\n*/\nwrite('notes.md');";
  assert.equal(problems({ ...DOCS, "a.ts": block }).length, 1);
  assert.equal(
    problems({ ...DOCS, "a.svelte": "<!--\ngone.md\n-->" }).length,
    1,
  );
  assert.equal(problems({ ...DOCS, "a.py": '"""See gone.md."""' }).length, 1);
});

test("a link that cannot be decoded is reported, not a crash", () => {
  assert.equal(problems({ ...DOCS, "b.md": "[a](100%.md)" }).length, 1);
});

test("a relative link is looked up from the document's own folder", () => {
  const link = (target) =>
    problems({ ...DOCS, "docs/guide/a.md": `[Trust](${target})` });
  assert.deepEqual(link("../trust.md#logins"), []);
  assert.deepEqual(link("#here"), []);
  assert.equal(link("trust.md").length, 1);
  assert.equal(link("../images/gone.png").length, 1);
});

test("other sites are left alone, the repository's own pages are not", () => {
  const page = (url) => problems({ ...DOCS, "b.md": `<${url}>` });
  assert.deepEqual(page("https://example.com/docs/x.md"), []);
  const own = "https://github.com/ssosa-dev-net/enodix/blob/main/docs";
  assert.deepEqual(page(`${own}/trust.md`), []);
  assert.equal(page(`${own}/gone.md`).length, 1);
});

test("the letters' case counts, on Windows too", () => {
  assert.equal(problems({ ...DOCS, "a.sh": "# docs/Trust.md" }).length, 1);
});

test("an exception holds for its file, and only while it is needed", () => {
  const exceptions = { "a.rs": ["BUILDING.md"] };
  const text = "// ring's BUILDING.md";
  assert.deepEqual(problems({ ...DOCS, "a.rs": text }, exceptions), []);
  assert.equal(
    problems({ ...DOCS, "a.rs": text, "b.rs": text }, exceptions).length,
    1,
  );
  assert.match(
    problems({ ...DOCS, "a.rs": "" }, exceptions)[0],
    /no longer needed/,
  );
});
