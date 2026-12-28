// The templates that make tables of command output
// (`crates/core/data/ntc-templates`), kept as ntc-templates publishes them:
//
//   npm run ntc-templates update          takes the newest and compares
//   npm run ntc-templates update <ref>    takes a branch, tag or commit
//   npm run ntc-templates compare         compares only
//
// `update` replaces the files and writes where they are from in
// `crates/core/data/ntc-templates.json`; no template is ever edited here.
// `compare` runs every sample output of ntc-templates through enodix's own
// TextFSM (`crates/core/src/tables`) and through Google's, and names each that
// differs in anything. It needs git, the network and Python 3.10 or newer
// (ENODIX_TEST_PYTHON, else `python3`, `python`, `py -3`).

import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const REPOSITORY = "https://github.com/networktocode/ntc-templates.git";
const SHIPPED = join(ROOT, "crates", "core", "data", "ntc-templates");
const SOURCE = `${SHIPPED}.json`;
const WORK = join(ROOT, "target", "ntc-templates");
const CLONE = join(WORK, "clone");
/** Google's engine, the version ours is a port of. */
const TEXTFSM = "textfsm==2.1.2";
const WINDOWS = process.platform === "win32";

function run(command, args, options = {}) {
  const done = spawnSync(command, args, {
    cwd: ROOT,
    stdio: "inherit",
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    ...options,
  });
  if (done.error) throw new Error(`${command}: ${done.error.message}`);
  if (done.status !== 0)
    throw new Error(`${command} ${args.join(" ")} exited with ${done.status}`);
  return done.stdout?.trim();
}

/** ntc-templates at `ref`, in CLONE; its commit. */
function fetchAt(ref) {
  const git = (...args) =>
    run("git", ["-C", CLONE, "-c", "core.autocrlf=false", ...args], {
      stdio: ["ignore", "pipe", "inherit"],
    });
  if (!existsSync(join(CLONE, ".git"))) {
    mkdirSync(CLONE, { recursive: true });
    git("init", "--quiet");
    git("remote", "add", "origin", REPOSITORY);
  }
  git("fetch", "--quiet", "--depth", "1", "origin", ref);
  git("checkout", "--quiet", "--force", "FETCH_HEAD");
  return {
    commit: git("rev-parse", "HEAD"),
    date: git("log", "-1", "--format=%cs"),
  };
}

/** The symbolic links among what `update` copies, from `git ls-tree -r`: a
 * copy would hold what the link leads to on this computer. */
export function linksIn(listing) {
  return listing
    .split("\n")
    .filter((line) => line.startsWith("120000 "))
    .map((line) => line.slice(line.indexOf("\t") + 1))
    .filter((path) =>
      /^"?(ntc_templates|LICENSE|pyproject\.toml)\b/.test(path),
    );
}

function update(ref) {
  const at = fetchAt(ref);
  const links = linksIn(
    run("git", ["-C", CLONE, "ls-tree", "-r", "HEAD"], {
      stdio: ["ignore", "pipe", "inherit"],
    }),
  );
  if (links.length > 0)
    throw new Error(`symbolic links are not taken: ${links.join(", ")}`);
  const project = readFileSync(join(CLONE, "pyproject.toml"), "utf8");
  const version = project.match(/^version = "([^"]+)"/m)?.[1] ?? "";
  const templates = join(CLONE, "ntc_templates", "templates");
  const files = readdirSync(templates).filter(
    (name) => name === "index" || name.endsWith(".textfsm"),
  );
  if (!files.includes("index") || files.length < 500)
    throw new Error(`${templates} does not hold the templates`);
  rmSync(SHIPPED, { recursive: true, force: true });
  mkdirSync(SHIPPED, { recursive: true });
  for (const name of files)
    copyFileSync(join(templates, name), join(SHIPPED, name));
  copyFileSync(join(CLONE, "LICENSE"), join(SHIPPED, "LICENSE"));
  const source = { repository: REPOSITORY, version, ...at };
  writeFileSync(SOURCE, `${JSON.stringify(source, null, 2)}\n`);
  console.log(
    `ntc-templates: ${files.length - 1} templates of ${version}, ${at.commit}`,
  );
}

/** The Python of an environment that has Google's TextFSM. */
function python() {
  const folder = join(WORK, "venv");
  const inside = join(
    folder,
    ...(WINDOWS ? ["Scripts", "python.exe"] : ["bin", "python"]),
  );
  if (!existsSync(inside)) {
    const own = process.env.ENODIX_TEST_PYTHON;
    const choices = [
      ...(own ? [[own]] : []),
      ["python3"],
      ["python"],
      ["py", "-3"],
    ];
    const works = ([command, ...args]) =>
      spawnSync(command, [
        ...args,
        "-c",
        "import sys; sys.exit(sys.version_info < (3, 10))",
      ]).status === 0;
    const found = choices.find(works);
    if (!found) throw new Error("no Python 3.10 or newer was found");
    run(found[0], [...found.slice(1), "-m", "venv", folder]);
  }
  run(inside, ["-m", "pip", "install", "--quiet", TEXTFSM]);
  return inside;
}

function compare() {
  const { commit } = JSON.parse(readFileSync(SOURCE, "utf8"));
  fetchAt(commit);
  const example = ["-p", "enodix-core", "--example", "ntc_tables"];
  const built = run(
    "cargo",
    ["build", "--quiet", ...example, "--message-format=json"],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  const program = built
    .split("\n")
    .map((line) => JSON.parse(line))
    .find((said) => said.executable && said.target?.name === "ntc_tables");
  run(python(), [
    join(ROOT, "scripts", "ntc-templates-compare.py"),
    program.executable,
    SHIPPED,
    join(CLONE, "tests"),
  ]);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [what, ref] = process.argv.slice(2);
  try {
    if (what === "update") update(ref ?? "master");
    else if (what !== "compare")
      throw new Error("say `update` or `compare` (see the top of this file)");
    compare();
  } catch (error) {
    console.error(`ntc-templates: ${error.message}`);
    process.exit(1);
  }
}
