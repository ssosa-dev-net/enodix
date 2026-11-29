import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  assemble,
  readFragments,
  release,
  strayUnreleased,
} from "./changelog.mjs";

function dirWith(files) {
  const dir = mkdtempSync(join(tmpdir(), "changelog-"));
  for (const [name, text] of Object.entries(files))
    writeFileSync(join(dir, name), text);
  return dir;
}

test("assembles in section order, entries by issue number, whatever the file order", () => {
  const dir = dirWith({
    "20-b.md": "Fixed\n\n- A fix [20]\n",
    "3-a.md": "Fixed\n\n- An older fix [3]\n",
    "100-c.md":
      "Security\n\n- Safer [100]\n\nNew\n\n- Something new,\n  on two lines [100]\n",
    "README.md": "not a fragment",
  });
  const { entries, errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.deepEqual(errors, []);
  assert.equal(
    assemble(entries),
    "### Security\n\n- Safer [100]\n\n### New\n\n- Something new,\n  on two lines [100]\n\n### Fixed\n\n- An older fix [3]\n- A fix [20]\n",
  );
});

test("a bad section is refused", () => {
  const dir = dirWith({ "1-x.md": "Added\n\n- Text [1]\n" });
  const { errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /1-x\.md: the first line must name a section/);
});

test("an empty file, a missing issue number and a bad name are refused", () => {
  const dir = dirWith({
    "1-empty.md": "",
    "2-none.md": "Fixed\n\n- No number.\n",
    "3-notext.md": "Fixed\n",
    "oops.md": "Fixed\n\n- Text [4]\n",
  });
  const { errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.equal(errors.length, 4);
  assert.ok(errors.some((e) => e.startsWith("1-empty.md: empty")));
  assert.ok(
    errors.some((e) => e.startsWith("2-none.md") && e.includes("issue number")),
  );
  assert.ok(
    errors.some((e) =>
      e.startsWith("3-notext.md: the Fixed entry has no text"),
    ),
  );
  assert.ok(errors.some((e) => e.startsWith("oops.md: name it")));
});

test("two fragments for one issue are both kept, in file name order", () => {
  const dir = dirWith({
    "7-b.md": "Fixed\n\n- Second [7]\n",
    "7-a.md": "Fixed\n\n- First [7]\n",
  });
  const { entries, errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.deepEqual(errors, []);
  assert.equal(assemble(entries), "### Fixed\n\n- First [7]\n- Second [7]\n");
});

test("release adds a version under Unreleased and keeps older sections", () => {
  const changelog =
    "# Changelog\n\nintro\n\n## Unreleased\n\n## 0.8.1\n\n### Fixed\n\n- Old [1]\n";
  const out = release(changelog, "0.9.0", [
    { section: "New", text: "- Shiny [5]" },
  ]);
  assert.match(
    out,
    /## Unreleased\n\nEntries wait .*changelog\.d\/[^]*\n\n## 0\.9\.0\n\n### New\n\n- Shiny \[5\]\n\n## 0\.8\.1\n\n### Fixed/,
  );
  assert.throws(
    () => release(out, "0.9.0", [{ section: "New", text: "- x [1]" }]),
    /already has/,
  );
  assert.throws(() => release(changelog, "0.9.0", []), /no fragments/);
});

test("a hand-written entry under Unreleased is named, by check and by release", () => {
  const pointer =
    "Entries wait as one file per pull request in `changelog.d/` and are added here\nat release time.";
  const changelog = `# Changelog\n\n## Unreleased\n\n${pointer}\n\n- A stray entry [9].\n\n## 0.8.1\n`;
  assert.deepEqual(strayUnreleased(changelog), ["- A stray entry [9]."]);
  assert.throws(
    () => release(changelog, "0.9.0", [{ section: "New", text: "- x [1]" }]),
    /starting with "- A stray entry \[9\]\."/,
  );
  assert.deepEqual(
    strayUnreleased(changelog.replace("- A stray entry [9].\n\n", "")),
    [],
  );
});

test("every bullet needs an issue number, not only the last", () => {
  const dir = dirWith({
    "5-a.md": "Fixed\n\n- First, no number.\n- Second [5]\n",
  });
  const { errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /First, no number/);
});

test("any file but README.md and <n>-<slug>.md is refused", () => {
  const dir = dirWith({
    "README.md": "x",
    "1-ok.md": "Fixed\n\n- Fine [1]\n",
    "notes.txt": "x",
    "2-bad_name.md": "Fixed\n\n- Text [2]\n",
  });
  const { errors } = readFragments(dir);
  rmSync(dir, { recursive: true });
  assert.equal(errors.length, 2);
  assert.ok(errors.some((e) => e.startsWith("notes.txt: name it")));
  assert.ok(errors.some((e) => e.startsWith("2-bad_name.md: name it")));
});
