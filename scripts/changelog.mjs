// The changelog is assembled from fragments in changelog.d/ (see its README).
//
//   node scripts/changelog.mjs check              validate, print the Unreleased section
//   node scripts/changelog.mjs release <version>  write it into CHANGELOG.md, delete the fragments
//
// No dependencies; tested by scripts/changelog.test.mjs (`npm run test:changelog`).
import {
  existsSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// The headings of CHANGELOG.md, in the order a release lists them.
export const SECTIONS = [
  "Security",
  "New",
  "Changed",
  "Fixed",
  "For contributors",
];

const NAME = /^(\d+)-[a-z0-9]+(?:-[a-z0-9]+)*\.md$/;
const POINTER =
  "Entries wait as one file per pull request in `changelog.d/` and are added here\nat release time.";

// Parse one fragment's text into [{ section, text }]; errors are pushed to `errors`.
export function parseFragment(name, content, errors) {
  const entries = [];
  let current = null;
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  for (const line of lines) {
    if (SECTIONS.includes(line.trim())) {
      current = { section: line.trim(), lines: [] };
      entries.push(current);
    } else if (current) {
      current.lines.push(line);
    } else if (line.trim() !== "") {
      errors.push(
        `${name}: the first line must name a section (${SECTIONS.join(", ")})`,
      );
      return [];
    }
  }
  if (entries.length === 0) {
    errors.push(`${name}: empty, it needs a section line and an entry`);
    return [];
  }
  const out = [];
  for (const e of entries) {
    const text = e.lines.join("\n").trim();
    if (text === "") {
      errors.push(`${name}: the ${e.section} entry has no text`);
    } else if (!text.startsWith("- ")) {
      errors.push(`${name}: the ${e.section} entry must start with "- "`);
    } else {
      const bad = text.split(/\n(?=- )/).find((b) => !/\[\d+\]\.?$/.test(b));
      if (bad) {
        errors.push(
          `${name}: the ${e.section} entry "${bad.split("\n")[0]}" must end with the issue number in brackets, like [128]`,
        );
      } else {
        out.push({ section: e.section, text });
      }
    }
  }
  return out;
}

// Read every fragment in `dir`. Returns { entries, errors }, entries ordered
// by issue number, then file name, so merge order never matters.
export function readFragments(dir) {
  const errors = [];
  const files = existsSync(dir)
    ? readdirSync(dir).filter((f) => f !== "README.md")
    : [];
  const named = [];
  for (const f of files) {
    const m = NAME.exec(f);
    if (!m) {
      errors.push(
        `${f}: name it <issue number>-<short-slug>.md, like 128-known-hosts.md`,
      );
      continue;
    }
    named.push({ f, issue: Number(m[1]) });
  }
  named.sort(
    (a, b) => a.issue - b.issue || (a.f < b.f ? -1 : a.f > b.f ? 1 : 0),
  );
  const entries = [];
  for (const { f } of named) {
    entries.push(
      ...parseFragment(f, readFileSync(join(dir, f), "utf8"), errors),
    );
  }
  return { entries, files: named.map((n) => n.f), errors };
}

// The lines under "## Unreleased" in CHANGELOG.md that are not the pointer:
// entries a pull request still wrote there by hand.
export function strayUnreleased(changelog) {
  const lines = changelog.replace(/\r\n/g, "\n").split("\n");
  const start = lines.indexOf("## Unreleased");
  if (start < 0) return [];
  let next = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  if (next < 0) next = lines.length;
  const pointer = POINTER.split("\n").map((l) => l.trim());
  return lines
    .slice(start + 1, next)
    .filter((l) => l.trim() !== "" && !pointer.includes(l.trim()));
}

function strayMessage(stray) {
  return `CHANGELOG.md: "## Unreleased" holds text of its own, starting with "${stray[0]}". Move it to a fragment in changelog.d/ (see its README) and leave only the pointer line.`;
}

// The sections as markdown, "### Heading" blocks in the fixed order.
export function assemble(entries) {
  const blocks = [];
  for (const s of SECTIONS) {
    const mine = entries.filter((e) => e.section === s);
    if (mine.length)
      blocks.push(`### ${s}\n\n${mine.map((e) => e.text).join("\n")}\n`);
  }
  return blocks.join("\n");
}

// CHANGELOG.md with a "## <version>" section added under "## Unreleased".
export function release(changelog, version, entries) {
  const text = changelog.replace(/\r\n/g, "\n");
  const lines = text.split("\n");
  const start = lines.indexOf("## Unreleased");
  if (start < 0) throw new Error('CHANGELOG.md has no "## Unreleased" heading');
  if (lines.includes(`## ${version}`))
    throw new Error(`CHANGELOG.md already has ## ${version}`);
  const stray = strayUnreleased(text);
  if (stray.length) throw new Error(strayMessage(stray));
  if (entries.length === 0) throw new Error("no fragments to release");
  let next = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  if (next < 0) next = lines.length;
  const head = lines.slice(0, start);
  const tail = lines.slice(next);
  return [
    ...head,
    "## Unreleased",
    "",
    ...POINTER.split("\n"),
    "",
    `## ${version}`,
    "",
    ...assemble(entries).split("\n"),
    ...tail,
  ].join("\n");
}

function main(argv) {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const dir = join(root, "changelog.d");
  const [command, version] = argv;
  if (command !== "check" && command !== "release") {
    console.error(
      "usage: node scripts/changelog.mjs check | release <version>",
    );
    return 2;
  }
  const { entries, files, errors } = readFragments(dir);
  if (errors.length) {
    for (const e of errors) console.error(e);
    return 1;
  }
  if (command === "check") {
    const path = join(root, "CHANGELOG.md");
    const stray = existsSync(path)
      ? strayUnreleased(readFileSync(path, "utf8"))
      : [];
    if (stray.length) {
      console.error(strayMessage(stray));
      return 1;
    }
    console.log(
      entries.length ? assemble(entries) : "(no fragments: nothing unreleased)",
    );
    return 0;
  }
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version ?? "")) {
    console.error("release needs a version, like 0.9.0");
    return 2;
  }
  const path = join(root, "CHANGELOG.md");
  let out;
  try {
    out = release(readFileSync(path, "utf8"), version, entries);
  } catch (e) {
    console.error(e.message);
    return 1;
  }
  writeFileSync(path, out);
  for (const f of files) rmSync(join(dir, f));
  console.log(
    `CHANGELOG.md: added ## ${version} from ${files.length} fragment(s)`,
  );
  return 0;
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  process.exit(main(process.argv.slice(2)));
}
