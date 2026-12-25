// Tests of how the smoke test is put together, which need no Windows and no
// app (`npm run smoke:check`): the table of areas, what a run takes from it,
// and that no file uses a name it neither has nor imports. That a run fails
// on such a name would show only on Windows, after twenty minutes.

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import ts from "typescript";

import { AREAS } from "./areas.mjs";
import { groupsOf, planned } from "./plan.mjs";
import { stateIndex } from "./start.mjs";

const names = (areas) => areas.map((area) => area.name);

test("each area has a name of its own, a known state and earlier needs", () => {
  const before = new Set();
  for (const area of AREAS) {
    assert.ok(!before.has(area.name), `${area.name} is there twice`);
    stateIndex(area.start);
    if (area.leaves)
      assert.ok(stateIndex(area.leaves) > stateIndex(area.start), area.name);
    for (const need of area.needs ?? [])
      assert.ok(before.has(need), `${area.name} needs ${need} before it`);
    assert.equal(typeof area.run, "function");
    before.add(area.name);
  }
});

test("a whole run takes every area, in the table's order", () => {
  assert.deepEqual(planned(AREAS), AREAS);
});

test("CI runs every group on a pull request", () => {
  const workflow = readFileSync(".github/workflows/ci.yml", "utf8");
  const listed = /'pull_request' && '(\["[^']*\])' \|\|/.exec(workflow);
  assert.ok(listed, "ci.yml lists the groups of a pull request");
  assert.deepEqual(JSON.parse(listed[1]), groupsOf(AREAS));
});

test("the groups together take every area", () => {
  const taken = new Set(
    groupsOf(AREAS).flatMap((group) => names(planned(AREAS, { group }))),
  );
  assert.deepEqual(new Set(names(AREAS)), taken);
});

const table = [
  { name: "a", group: "one" },
  { name: "b", group: "one", needs: ["a"] },
  { name: "c", group: "two", needs: ["b"] },
  { name: "d", group: "two" },
];

test("an area brings what it needs, and what that needs", () => {
  assert.deepEqual(names(planned(table, { only: "c" })), ["a", "b", "c"]);
  assert.deepEqual(names(planned(table, { only: "d, a" })), ["a", "d"]);
  assert.deepEqual(names(planned(table, { group: "one" })), ["a", "b"]);
  assert.deepEqual(names(planned(table, { group: "two" })), names(table));
});

test("an unknown name is refused, with those there are", () => {
  assert.throws(() => planned(table, { only: "e" }), /no area e: .*a, b, c, d/);
  assert.throws(() => planned(table, { group: "x" }), /no group x: .*one, two/);
});

test("no file of the smoke test uses a name it does not have", () => {
  const folder = import.meta.dirname;
  const files = readdirSync(folder)
    .filter((file) => file.endsWith(".mjs"))
    .map((file) => join(folder, file));
  files.push(join(folder, "..", "smoke.mjs"));
  const program = ts.createProgram(files, {
    allowJs: true,
    checkJs: true,
    noEmit: true,
    target: ts.ScriptTarget.ESNext,
    module: ts.ModuleKind.NodeNext,
    lib: ["lib.esnext.d.ts", "lib.dom.d.ts"],
    types: [],
  });
  // Node's own, which have no types here.
  const node = new Set(["process", "Buffer"]);
  const wrong = program
    .getSemanticDiagnostics()
    // "Cannot find name", in its variants.
    .filter(({ code }) => [2304, 2552, 2580, 2591, 18004].includes(code))
    .filter(
      ({ file, start, length }) =>
        !node.has(file.text.slice(start, start + length)),
    )
    .filter(({ file, start }) => !inImport(file, start))
    .map(
      ({ file, start, messageText }) =>
        `${file.fileName}:${file.getLineAndCharacterOfPosition(start).line + 1}: ${ts.flattenDiagnosticMessageText(messageText, " ")}`,
    );
  assert.deepEqual(wrong, []);
});

/** Whether `position` is in an import (of node:fs and the like). */
function inImport(file, position) {
  return file.statements.some(
    (statement) =>
      ts.isImportDeclaration(statement) &&
      statement.pos <= position &&
      position < statement.end,
  );
}
