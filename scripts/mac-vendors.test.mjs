import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { age, LIST, listOf, readCsv, readRegistry } from "./mac-vendors.mjs";

const LARGE = { path: "oui.csv", registry: "MA-L", digits: 6 };
const HEADER = "Registry,Assignment,Organization Name,Organization Address\r\n";

test("quoted fields keep their commas, quotes and line ends", () => {
  assert.deepEqual(readCsv('a,"b, ""c""\nd",e\r\nf,,\n'), [
    ["a", 'b, "c"\nd', "e"],
    ["f", "", ""],
  ]);
  assert.throws(() => readCsv('a,"b'), /cut off/);
});

test("a file that is no registry is refused", () => {
  assert.throws(() => readRegistry("<html>", LARGE), /columns/);
  assert.throws(
    () => readRegistry(`${HEADER}MA-L,12,Short,\r\n`, LARGE),
    /no block/,
  );
});

test("the list is sorted, one line each, a prefix twice names both", () => {
  const blocks = readRegistry(
    `${HEADER}MA-L,080030,"NETWORK  RESEARCH\nCORP",x\r\nMA-L,00000C,"Cisco Systems, Inc",x\r\nMA-L,080030,CERN,x\r\nMA-L,080030,CERN,x\r\nMA-L,0000FF,,\r\n`,
    LARGE,
  );
  const list = listOf(blocks, "2026-12-26");
  assert.deepEqual(list.split("\n").slice(2), [
    "# date: 2026-12-26",
    "00000C\tCisco Systems, Inc",
    "0000FF\tPrivate",
    "080030\tNETWORK RESEARCH CORP / CERN",
    "",
  ]);
  assert.equal(age(list, new Date("2027-01-25T12:00:00Z")).days, 30);
});

test("the shipped list is one the app can read", () => {
  const list = readFileSync(LIST, "utf8");
  assert.match(age(list).date, /^20\d\d-/);
  const prefixes = list
    .split("\n")
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => /^([0-9A-F]{6,9})\t\S/.exec(line)?.[1]);
  assert.ok(prefixes.length > 50_000);
  assert.ok(prefixes.every(Boolean), "every line has a prefix and a name");
  for (let at = 1; at < prefixes.length; at++)
    assert.ok(prefixes[at - 1] < prefixes[at], `${prefixes[at]} is in order`);
});
