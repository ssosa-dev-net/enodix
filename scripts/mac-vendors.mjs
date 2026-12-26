// Renews the MAC vendor list the app ships (`crates/core/data/mac-vendors.txt`,
// #685): `npm run mac-vendors`. It is a step of each release
// (docs/dev/releasing.md); the app itself never looks anything up online.
//
// The source is the public listing of the IEEE Registration Authority, from
// the IEEE itself: the large (24 bits), medium (28) and small (36) blocks,
// and the older individual ones (36). The IEEE asserts no copyright in the
// listing and does not restrict its distribution; it asks that it is taken
// from the IEEE and renewed regularly. (Its words are kept in the copyright
// file of Debian's `ieee-data` package.) Only the prefixes and the names are
// kept, not the addresses of the companies.
//
//   node scripts/mac-vendors.mjs         downloads and writes the list
//   node scripts/mac-vendors.mjs age     says how old the list is
//
// Behind a proxy: NODE_USE_ENV_PROXY=1.

import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const LIST = fileURLToPath(
  new URL("../crates/core/data/mac-vendors.txt", import.meta.url),
);

/** Each registry: its file, its name in it, and the digits of a prefix. */
const REGISTRIES = [
  { path: "oui/oui.csv", registry: "MA-L", digits: 6 },
  { path: "oui28/mam.csv", registry: "MA-M", digits: 7 },
  { path: "oui36/oui36.csv", registry: "MA-S", digits: 9 },
  { path: "iab/iab.csv", registry: "IAB", digits: 9 },
];
const SITE = "https://standards-oui.ieee.org/";
const HEADER =
  "Registry,Assignment,Organization Name,Organization Address".split(",");

/** Days after which a release should not go out with the list as it is. */
export const OLD_AFTER_DAYS = 60;

/** The rows of a CSV text: quoted fields may hold commas, line ends and
 * doubled quotes. */
export function readCsv(text) {
  const rows = [];
  let row = [];
  let field = "";
  let quoted = false;
  for (let at = 0; at < text.length; at++) {
    const char = text[at];
    if (quoted) {
      if (char !== '"') field += char;
      else if (text[at + 1] === '"') {
        field += '"';
        at++;
      } else quoted = false;
    } else if (char === '"') quoted = true;
    else if (char === ",") {
      row.push(field);
      field = "";
    } else if (char === "\n") {
      row.push(field.replace(/\r$/, ""));
      rows.push(row);
      row = [];
      field = "";
    } else field += char;
  }
  if (quoted) throw new Error("a quoted field never ends: the file is cut off");
  if (field || row.length) rows.push([...row, field]);
  return rows;
}

/** `prefix -> names` of one registry's file; throws if it is not one. */
export function readRegistry(text, { path, registry, digits }) {
  const [header, ...rows] = readCsv(text);
  if (header?.join() !== HEADER.join())
    throw new Error(`${path} does not start with the columns it had`);
  return rows.map((row) => {
    const [kind, prefix, name] = row;
    if (
      row.length !== HEADER.length ||
      kind !== registry ||
      !new RegExp(`^[0-9A-F]{${digits}}$`).test(prefix)
    )
      throw new Error(`${path} has a row that is no block: ${row.join(",")}`);
    // One line of plain text, whatever was registered.
    const plain = name.replace(/[\s\p{Cc}\p{Cf}]+/gu, " ").trim();
    return [prefix, plain || "Private"];
  });
}

/** The list as the app reads it: sorted by prefix, one line each. A prefix
 * registered twice names both. */
export function listOf(blocks, date) {
  const names = new Map();
  for (const [prefix, name] of blocks) {
    const known = names.get(prefix) ?? [];
    if (!known.includes(name)) known.push(name);
    names.set(prefix, known);
  }
  const lines = [...names]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([prefix, known]) => `${prefix}\t${known.join(" / ")}\n`);
  return (
    "# Written by scripts/mac-vendors.mjs from the public listing of the IEEE\n" +
    "# Registration Authority (standards-oui.ieee.org). Do not edit.\n" +
    `# date: ${date}\n` +
    lines.join("")
  );
}

const dateOf = (list) => /^# date: (\d{4}-\d{2}-\d{2})$/m.exec(list)?.[1];
const blocksIn = (list) => list.match(/^[0-9A-F]+\t/gm)?.length ?? 0;

/** The list's date and its age in days. */
export function age(list = readFileSync(LIST, "utf8"), now = new Date()) {
  const date = dateOf(list);
  if (!date) throw new Error("the MAC vendor list says no date");
  return { date, days: Math.floor((now - new Date(date)) / 86_400_000) };
}

async function download() {
  const blocks = await Promise.all(
    REGISTRIES.map(async (registry) => {
      const answer = await fetch(SITE + registry.path);
      if (!answer.ok)
        throw new Error(`${registry.path}: the IEEE answered ${answer.status}`);
      return readRegistry(await answer.text(), registry);
    }),
  );
  return listOf(blocks.flat(), new Date().toISOString().slice(0, 10));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv[2] === "age") {
    const { date, days } = age();
    console.log(`The MAC vendor list is of ${date}, ${days} days old.`);
    if (days > OLD_AFTER_DAYS) {
      console.error("Renew it before a release: npm run mac-vendors");
      process.exitCode = 1;
    }
  } else {
    const list = await download();
    let before = "";
    try {
      before = readFileSync(LIST, "utf8");
    } catch {
      // The first one.
    }
    // The listing only grows: far fewer blocks is a download gone wrong.
    if (blocksIn(list) < blocksIn(before) * 0.98)
      throw new Error(
        `only ${blocksIn(list)} blocks, where the list has ${blocksIn(before)}: not written`,
      );
    writeFileSync(LIST, list);
    console.log(
      `${blocksIn(list)} blocks written (${blocksIn(before)} before).`,
    );
  }
}
