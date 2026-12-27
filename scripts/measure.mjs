// Measures the release build under load (#80): the Hosts view on a
// generated workspace of known size, and the terminal (throughput with and
// without keyword highlighting, twenty panes streaming at once, a scrollback
// of 100,000 lines). It drives the built app over WebView2's DevTools
// protocol, as the smoke test does, on ports of its own.
//
//   npm run app:build && npm run measure
//   npm run measure:hidden        the same on a desktop of its own (Windows)
//
// Every figure is the median of `--runs` launches, kept with their range.
// Before each launch the machine's state is sampled (processor use, build
// processes running, a fixed loop's time here and in the page). The
// figures go to target/measure/last.json and are compared, either:
//
// - with a build measured alongside (`--against <folder of its
//   enodix.exe>`, main's build say): the two take turns launch by launch,
//   so a busy machine weighs on both alike. This is how a change is judged
//   on a machine that is in use. Or
// - with the baseline (scripts/measure-baseline.json), only when this run
//   and the baseline were both made on a quiet machine (no build running,
//   the processors at most 5% busy), on the same machine and display, at
//   the same calibration speed (within 10%).
//
// A figure is worse only when its median moved beyond its margin and the
// two sides' ranges do not overlap. Exit codes: 0 nothing worse, 1 worse
// (or the run failed), 3 not judged (the comparison was not valid; the
// table is still printed, without a verdict in any row).
//
// Options:
//   --hosts <n>        hosts in the generated workspace (default 5000)
//   --folders <n>      folders they are spread over (default 100)
//   --runs <n>         launches per part and build (default 5)
//   --parts <list>     hosts,terminal (default both)
//   --against <folder> measure that build too, in turns, and compare with it
//   --save             write the figures into the baseline (merged by name);
//                      refused on a machine that is not quiet
//   --force            save even then
//   --baseline <file>  the baseline to compare with and save to
//   --strict           judge even when the comparison is not valid
//   --keep             keep the generated workspace and data folders
//
// Where it finds what it runs: target/release/enodix.exe (MEASURE_APP_FOLDER
// to change), and the test SSH server it builds in release
// (target/release/examples/test_ssh_server.exe; MEASURE_TEST_SERVER for one
// built beforehand). Windows only, like the smoke test. Never run two at a
// time, nor beside a smoke run of the same ports (none are shared).

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

// Ports of its own: the smoke test's are 22722-22731 and 9333.
const SSH_PORT = 22922;
const DEVTOOLS_PORT = 9533;
const USERNAME = "engineer";
const PASSWORD = "correct horse";
const PROMPT = "test-ssh$";
/** Output of one terminal's throughput run: `lines <n>` of the test shell. */
const THROUGHPUT_LINES = 200_000;
const SCROLLBACK_LINES = 100_000;
const PANES = 20;
const PANE_LINES = 20_000;
/** What the filter matches: every host's name starts with it. */
const ALL = "perf";

const APP_FOLDER = process.env.MEASURE_APP_FOLDER || join("target", "release");
const DEFAULT_BASELINE = join("scripts", "measure-baseline.json");

/**
 * How each figure is judged, by the end of its name: whether lower or
 * higher is better, and the margin a later run may be worse by (relative,
 * plus an absolute slack for small figures). `null`: kept, never judged.
 */
const JUDGED = [
  ["LongestFrameMs", { better: "lower", relative: 0.5, absolute: 50 }],
  ["Ms", { better: "lower", relative: 0.25, absolute: 20 }],
  ["Fps", { better: "higher", relative: 0.15, absolute: 3 }],
  ["MBps", { better: "higher", relative: 0.25, absolute: 0.2 }],
  ["MB", { better: "lower", relative: 0.25, absolute: 10 }],
  ["Nodes", { better: "lower", relative: 0.1, absolute: 100 }],
  ["Count", null],
];

function judgeOf(name) {
  if (name.startsWith("display")) return null;
  // The worst of eight keystrokes: one sample, too scattered to judge.
  if (name.endsWith("WorstMs")) return null;
  for (const [ending, judge] of JUDGED) if (name.endsWith(ending)) return judge;
  return null;
}

function parseArguments(argv) {
  const options = {
    hosts: 5000,
    folders: 100,
    runs: 5,
    parts: ["hosts", "terminal"],
    save: false,
    baseline: DEFAULT_BASELINE,
    strict: false,
    keep: false,
    against: null,
    force: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = () => {
      const next = argv[++i];
      if (next === undefined) usage(`${arg} needs a value`);
      return next;
    };
    if (arg === "--hosts") options.hosts = Number(value());
    else if (arg === "--folders") options.folders = Number(value());
    else if (arg === "--runs") options.runs = Number(value());
    else if (arg === "--parts") options.parts = value().split(",");
    else if (arg === "--save") options.save = true;
    else if (arg === "--baseline") options.baseline = value();
    else if (arg === "--strict") options.strict = true;
    else if (arg === "--keep") options.keep = true;
    else if (arg === "--against") options.against = value();
    else if (arg === "--force") options.force = true;
    else usage(`unknown argument ${arg}`);
  }
  for (const key of ["hosts", "folders", "runs"]) {
    if (!Number.isInteger(options[key]) || options[key] < 1)
      usage(`--${key} must be a whole number above 0`);
  }
  if (options.hosts > 99_999) usage("--hosts: at most 99999");
  for (const part of options.parts) {
    if (part !== "hosts" && part !== "terminal") usage(`unknown part ${part}`);
  }
  return options;
}

function usage(problem) {
  console.error(`measure: ${problem}`);
  console.error(
    "usage: node scripts/measure.mjs [--hosts n] [--folders n] [--runs n] [--parts hosts,terminal] [--save] [--baseline file] [--strict] [--keep] [--against folder] [--force]",
  );
  process.exit(2);
}

function fail(message) {
  console.error(`measure: ${message}`);
  cleanUp();
  process.exit(1);
}

const children = [];
const temporary = [];
let keepFolders = false;

function cleanUp() {
  for (const child of children) {
    if (child.exitCode === null) child.kill();
  }
  if (keepFolders) {
    for (const folder of temporary) console.log(`kept ${folder}`);
    return;
  }
  for (const folder of temporary) {
    try {
      rmSync(folder, { recursive: true, force: true });
    } catch {
      // WebView2 may still hold a file for a moment; the folder is in TEMP.
    }
  }
}

function temporaryFolder(prefix) {
  const folder = mkdtempSync(join(os.tmpdir(), prefix));
  temporary.push(folder);
  return folder;
}

// ---------------------------------------------------------------- workspace

/** The name of host `i` (from 1): every name starts with `ALL`. */
const hostName = (i) => `perf-${String(i).padStart(5, "0")}`;

/**
 * A workspace of `hosts` hosts spread evenly over `folders` folders at the
 * root, each host a file of its own with a name and an address. The same
 * arguments always give the same workspace.
 */
function generateWorkspace(hosts, folders) {
  const root = temporaryFolder("enodix-measure-workspace-");
  const perFolder = Math.ceil(hosts / folders);
  for (let f = 0; f < folders; f++) {
    const folder = `site-${String(f + 1).padStart(3, "0")}`;
    mkdirSync(join(root, folder));
    writeFileSync(
      join(root, folder, "_folder.yaml"),
      `description: Site ${f + 1}\n`,
    );
    for (
      let i = f * perFolder + 1;
      i <= Math.min(hosts, (f + 1) * perFolder);
      i++
    ) {
      const address = `10.${(i >> 16) & 255}.${(i >> 8) & 255}.${i & 255}`;
      writeFileSync(
        join(root, folder, `${hostName(i)}.yaml`),
        `name: ${hostName(i)}\naddress: ${address}\n`,
      );
    }
  }
  return root;
}

/** A data folder whose app opens `workspace` on launch, with these
 * preferences. */
function dataFolder(workspace, preferences = {}) {
  // No update check: nothing is asked of the network.
  preferences = { check_for_updates: false, ...preferences };
  const folder = temporaryFolder("enodix-measure-data-");
  // JSON is valid YAML, and quotes the Windows path safely.
  writeFileSync(
    join(folder, "state.yaml"),
    JSON.stringify({ last_workspace: workspace, workspaces: [workspace] }),
  );
  writeFileSync(join(folder, "preferences.yaml"), JSON.stringify(preferences));
  return folder;
}

// ------------------------------------------------------------- the programs

function startServer() {
  let program = process.env.MEASURE_TEST_SERVER;
  if (!program) {
    // In release: a debug server would be what limits the throughput.
    const build = spawnSync(
      "cargo",
      [
        "build",
        "--release",
        "-p",
        "enodix-core",
        "--example",
        "test_ssh_server",
      ],
      { stdio: "inherit" },
    );
    if (build.status !== 0) fail("could not build the test SSH server");
    program = join("target", "release", "examples", "test_ssh_server.exe");
  }
  const server = spawn(program, [String(SSH_PORT)], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  children.push(server);
  return new Promise((resolve, reject) => {
    server.stdout.once("data", resolve);
    server.once("exit", () => reject(new Error("the test SSH server exited")));
  });
}

let userData = null;

// ------------------------------------------------- the state of the machine

/**
 * What a launch was measured under, collected per build (`side`): how busy
 * the processors were in the 2 s before it (the app not running), how many
 * build processes were running, and a fixed loop's time in this script and
 * in the page (a slower processor clock, or one shared with other work,
 * shows there). Every timing figure depends on these; the counts and
 * memory figures do not.
 */
const conditionsOf = () => ({ cpu: [], builds: [], node: [], page: [] });

/** The build being measured now, and where its figures and conditions go. */
let side = null;

/** Build tools whose processes mean the machine is busy. */
const BUILD_TOOLS = [
  "cargo.exe",
  "rustc.exe",
  "link.exe",
  "lld-link.exe",
  "cl.exe",
  "msbuild.exe",
  "esbuild.exe",
];

/** The fixed loop (some 20 M multiplications); the same text runs in the page. */
const CALIBRATION_LOOP = `(() => {
  const times = [];
  for (let round = 0; round < 5; round++) {
    const start = performance.now();
    let x = 1;
    for (let i = 0; i < 20000000; i++) x = Math.imul(x ^ i, 2654435761) >>> 0;
    times.push(performance.now() - start + (x === -1 ? 1 : 0));
  }
  times.sort((a, b) => a - b);
  return times[2];
})()`;

function cpuTimes() {
  let busy = 0;
  let total = 0;
  for (const { times } of os.cpus()) {
    const all = times.user + times.nice + times.sys + times.idle + times.irq;
    total += all;
    busy += all - times.idle;
  }
  return { busy, total };
}

function buildProcesses() {
  const listed =
    spawnSync("tasklist", ["/FO", "CSV", "/NH"], {
      encoding: "utf8",
      windowsHide: true,
    }).stdout ?? "";
  return listed
    .split(/\r?\n/)
    .map((line) => line.split('","')[0]?.replace(/^"/, "").toLowerCase())
    .filter((name) => BUILD_TOOLS.includes(name)).length;
}

/** Samples the machine's state before a launch, into the current side. */
async function sampleConditions() {
  const before = cpuTimes();
  await sleep(2000);
  const after = cpuTimes();
  side.conditions.cpu.push(
    (100 * (after.busy - before.busy)) /
      Math.max(1, after.total - before.total),
  );
  side.conditions.builds.push(buildProcesses());
  side.conditions.node.push(new Function(`return ${CALIBRATION_LOOP}`)());
}

/** The same loop in the page, once it has loaded (not while timing). */
async function calibratePage(client) {
  side.conditions.page.push(await client.evaluate(CALIBRATION_LOOP));
}

/** Starts the current side's app on `data`, after sampling the machine;
 * resolves to the process and the time it was started (`performance.now()`
 * of this script). */
async function startApp(data) {
  await sampleConditions();
  const started = performance.now();
  // --smoke: only a test run honours the credential store and web links
  // variables below (#98).
  const app = spawn(join(side.folder, "enodix.exe"), ["--smoke"], {
    stdio: ["ignore", "ignore", "inherit"],
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${DEVTOOLS_PORT}`,
      WEBVIEW2_USER_DATA_FOLDER: userData,
      ENODIX_DATA_DIR: data,
      // Nothing of the user's: no keychain, no agent, no update server,
      // no browser.
      ENODIX_CREDENTIAL_STORE: "memory",
      SSH_AUTH_SOCK: String.raw`\\.\pipe\enodix-measure-no-agent`,
      ENODIX_UPDATE_ENDPOINT: "http://127.0.0.1:1/latest.json",
      ENODIX_WEB_LINKS_TO: join(data, "opened-links.txt"),
    },
  });
  children.push(app);
  return { app, started };
}

async function stopApp(app, client) {
  client?.close();
  app.kill();
  await new Promise((resolve) =>
    app.exitCode === null ? app.once("exit", resolve) : resolve(),
  );
  // WebView2's browser outlives the app for a moment; the next copy needs
  // the user data folder.
  await sleep(1500);
}

// ------------------------------------------------------ the DevTools client

async function until(description, probe, timeout = 30_000, every = 50) {
  const deadline = performance.now() + timeout;
  let last;
  while (performance.now() < deadline) {
    try {
      last = await probe();
      if (last) return last;
    } catch (error) {
      last = error;
    }
    await sleep(every);
  }
  await pictureOfFailure();
  fail(`timed out waiting for ${description} (last: ${String(last)})`);
}

/** The page last connected to, for a picture when a wait fails. */
let current = null;

/** Keeps a picture of the window in target/measure/failure.png. */
async function pictureOfFailure() {
  try {
    const { data } = await current.send("Page.captureScreenshot");
    mkdirSync(join("target", "measure"), { recursive: true });
    writeFileSync(
      join("target", "measure", "failure.png"),
      Buffer.from(data, "base64"),
    );
    console.error(
      "measure: a picture of the window is in target/measure/failure.png",
    );
  } catch {
    // No page, or it is gone.
  }
}

async function connect() {
  const page = await until(
    "the app's webview",
    async () => {
      const response = await fetch(
        `http://127.0.0.1:${DEVTOOLS_PORT}/json/list`,
      );
      return (await response.json()).find((target) => target.type === "page");
    },
    60_000,
    25,
  );
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", reject);
  });
  let nextId = 0;
  const pending = new Map();
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    const waiter = pending.get(message.id);
    if (!waiter) return;
    pending.delete(message.id);
    if (message.error) waiter.reject(new Error(message.error.message));
    else waiter.resolve(message.result);
  });
  socket.addEventListener("close", () => {
    for (const waiter of pending.values())
      waiter.reject(new Error("page gone"));
    pending.clear();
  });
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });
  /** The value of `expression`, a promise awaited. */
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
    });
    if (exceptionDetails) {
      const detail = exceptionDetails.exception?.description ?? "";
      throw new Error(`page error: ${exceptionDetails.text} ${detail}`);
    }
    return result.value;
  };
  current = { send, evaluate, close: () => socket.close() };
  return current;
}

/** The page's JavaScript heap after a full collection, in MB. */
async function heapMB(client) {
  await client.send("HeapProfiler.collectGarbage");
  await sleep(200);
  await client.send("HeapProfiler.collectGarbage");
  const { usedSize } = await client.send("Runtime.getHeapUsage");
  return usedSize / 1024 / 1024;
}

/**
 * Helpers installed in the page: a frame recorder (when each frame's
 * requestAnimationFrame callback ran, by performance.now(): the callback's
 * own argument is when the frame began, which after a long task can be
 * before it; a long gap is a window that could not draw, which is what a
 * user feels as a freeze) and a wait for the next frame.
 */
const PAGE_HELPERS = `(() => {
  if (window.__measure) return;
  const stats = (times, from = -Infinity, to = Infinity) => {
    const kept = times.filter((t) => t >= from && t <= to);
    const gaps = [];
    for (let i = 1; i < kept.length; i++) gaps.push(kept[i] - kept[i - 1]);
    gaps.sort((a, b) => a - b);
    const duration = kept.length > 1 ? kept.at(-1) - kept[0] : 0;
    return {
      frames: kept.length,
      duration,
      fps: duration > 0 ? ((kept.length - 1) * 1000) / duration : 0,
      longest: gaps.at(-1) ?? 0,
      p95: gaps[Math.floor(gaps.length * 0.95)] ?? 0,
    };
  };
  const frames = () => {
    const times = [];
    let on = true;
    const tick = () => {
      const t = performance.now();
      times.push(t);
      if (on) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    return { times, stop: () => (on = false) };
  };
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
  window.__measure = { stats, frames, frame, input: null, armed: null };
  addEventListener("input", (event) => (window.__measure.input = event.timeStamp), true);
})()`;

/** The Hosts view's part of the page: the tree and the filter field. */
const HOSTS_ROOT = `(() => {
  const tree = document.querySelector("nav[aria-label=Inventory]");
  const field = document.querySelector("input[data-host-filter]");
  let root = tree;
  while (root && !root.contains(field)) root = root.parentElement;
  return root;
})()`;

/** Watches the Hosts view for changes and records frames, before a key. */
function arm(client) {
  return client.evaluate(`(() => {
    const m = window.__measure;
    const root = ${HOSTS_ROOT};
    const armed = { last: performance.now(), recorder: m.frames() };
    armed.observer = new MutationObserver(() => (armed.last = performance.now()));
    armed.observer.observe(root, { subtree: true, childList: true, attributes: true, characterData: true });
    m.input = null;
    m.armed = armed;
  })()`);
}

/**
 * Waits until the Hosts view has not changed for `quiet` ms after the key
 * armed for, and resolves to how long it took to settle (from the input to
 * its last change drawn) and the longest frame from the input on (the
 * window blocked).
 */
function settled(client, quiet, timeout) {
  return client.evaluate(`(async () => {
    const m = window.__measure;
    const armed = m.armed;
    const started = performance.now();
    while (true) {
      await new Promise((resolve) => setTimeout(resolve, 25));
      const now = performance.now();
      if (m.input !== null && now - Math.max(armed.last, m.input) >= ${quiet}) break;
      if (now - started > ${timeout}) throw new Error("the Hosts view never settled");
    }
    armed.observer.disconnect();
    armed.recorder.stop();
    const input = m.input;
    const times = armed.recorder.times;
    // The last change, or the input itself when nothing changed (a key
    // that shows the same hosts).
    const changed = Math.max(armed.last, input);
    // Drawn: the second frame after it (the first lays it out and paints).
    const after = times.filter((t) => t > changed);
    const drawn = after[1] ?? after[0] ?? changed;
    // From the input on, to the end of the quiet time: the layout and
    // painting of the last change come after it. Not before the input: no
    // frame is drawn while DevTools delivers the key (some 30 ms), which
    // is not the app's doing.
    const frames = m.stats([input, ...times.filter((t) => t > input)]);
    return { settle: drawn - input, longest: frames.longest };
  })()`);
}

// ------------------------------------------------------------ the Hosts view

async function setFilter(client, text) {
  await client.evaluate(`(() => {
    const field = document.querySelector("input[data-host-filter]");
    field.focus();
    field.select();
  })()`);
  if (text === "") await key(client, "Backspace");
  else await client.send("Input.insertText", { text });
}

async function key(client, name) {
  if (name === "Backspace") {
    const event = {
      key: "Backspace",
      code: "Backspace",
      windowsVirtualKeyCode: 8,
    };
    await client.send("Input.dispatchKeyEvent", {
      type: "rawKeyDown",
      ...event,
    });
    await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  } else {
    await client.send("Input.insertText", { text: name });
  }
}

/** The figures of the Hosts view, from a launch on `workspace`. */
async function measureHosts(workspace, size) {
  const data = dataFolder(workspace);
  const { app, started } = await startApp(data);
  const client = await connect();
  // Start to the tree: the first folder row drawn. From the process's
  // start (WebView2's start and DevTools included), and inside the page
  // from its navigation start (what the interface's own loading costs),
  // read by the same probe that finds the row (within its 20 ms).
  const pageToTreeMs = await until(
    "the tree",
    () =>
      client.evaluate(
        `document.querySelector('nav [data-item=folder][data-path="site-001"]') ? performance.now() : null`,
      ),
    120_000,
    20,
  );
  const startToTreeMs = performance.now() - started;
  // The interface's script loaded and run (it is a module: run before
  // DOMContentLoaded ends).
  const domContentLoadedMs = await client.evaluate(
    `performance.getEntriesByType("navigation")[0]?.domContentLoadedEventEnd ?? null`,
  );
  await client.evaluate(PAGE_HELPERS);
  await calibratePage(client);
  await sleep(1000);
  const display = await client.evaluate(`(async () => {
    const recorder = window.__measure.frames();
    await new Promise((resolve) => setTimeout(resolve, 1000));
    recorder.stop();
    return window.__measure.stats(recorder.times);
  })()`);
  const heapStartMB = await heapMB(client);

  // A filter that matches every host.
  await arm(client);
  await setFilter(client, ALL);
  const all = await settled(client, 500, 180_000);
  const first = await client.evaluate(
    `!!document.querySelector('nav [data-host="site-001/${hostName(1)}.yaml"]')`,
  );
  if (!first) fail("the filter does not show the first host");
  const filterAllDomNodes = await client.evaluate(
    `document.getElementsByTagName("*").length`,
  );

  // Keystrokes in the filter box, each changing what it shows.
  const keys = [
    "-",
    "0",
    "0",
    "1",
    "Backspace",
    "Backspace",
    "Backspace",
    "Backspace",
  ];
  const blocks = [];
  const settles = [];
  for (const name of keys) {
    await sleep(300);
    await arm(client);
    await key(client, name);
    const { settle, longest } = await settled(client, 400, 60_000);
    blocks.push(longest);
    settles.push(settle);
  }
  const query = await client.evaluate(
    `document.querySelector("input[data-host-filter]").value`,
  );
  if (query !== ALL) fail(`the filter reads "${query}" after the keystrokes`);

  // Scrolling the tree, every host shown, 100 px a frame for 3 s.
  await sleep(500);
  const scroll = await client.evaluate(`(async () => {
    const m = window.__measure;
    const scrolls = (element) => {
      const style = getComputedStyle(element);
      return /(auto|scroll)/.test(style.overflowY) && element.scrollHeight > element.clientHeight + 1;
    };
    const tree = document.querySelector("nav[aria-label=Inventory]");
    let scroller = [tree, ...tree.querySelectorAll("*")].find(scrolls);
    for (let up = tree.parentElement; !scroller && up; up = up.parentElement)
      if (scrolls(up)) scroller = up;
    if (!scroller) throw new Error("nothing in the tree scrolls");
    scroller.scrollTop = 0;
    await m.frame();
    await m.frame();
    const times = [];
    await new Promise((resolve) => {
      const tick = () => {
        const t = performance.now();
        times.push(t);
        scroller.scrollTop += 100;
        const bottom = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
        if (t - times[0] < 3000 && !bottom) requestAnimationFrame(tick);
        else resolve();
      };
      requestAnimationFrame(tick);
    });
    return m.stats(times);
  })()`);

  // Seven filter changes, then the heap after a full collection.
  for (const text of ["", ALL, "perf-00", "", "perf-0", ALL, ""]) {
    await sleep(300);
    await arm(client);
    await setFilter(client, text);
    await settled(client, 500, 180_000);
  }
  const heapAfterFiltersMB = await heapMB(client);

  // Saving one host, as the host editor's Save does (host_save, the
  // workspace view sent back included), three times 2.5 s apart (the live
  // reload after each runs meanwhile); the median.
  const saveHostMs = await client.evaluate(`(async () => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const view = await invoke("workspace_current");
    let shown = view.tree.folders[0].hosts[0];
    const times = [];
    for (let i = 0; i < 3; i++) {
      await new Promise((resolve) => setTimeout(resolve, 2500));
      const next = { ...shown, description: "measured " + i };
      const start = performance.now();
      await invoke("host_save", { workspace: view.root, shown, host: next });
      times.push(performance.now() - start);
      shown = next;
    }
    times.sort((a, b) => a - b);
    return times[1];
  })()`);
  const window = await client.evaluate(
    `[innerWidth, innerHeight, devicePixelRatio]`,
  );
  await stopApp(app, client);

  const p = `hosts.${size}.`;
  return {
    metrics: {
      [`${p}startToTreeMs`]: startToTreeMs,
      [`${p}pageToTreeMs`]: pageToTreeMs,
      [`${p}domContentLoadedMs`]: domContentLoadedMs,
      [`${p}filterAllMs`]: all.settle,
      [`${p}filterAllLongestFrameMs`]: all.longest,
      [`${p}filterAllDomNodes`]: filterAllDomNodes,
      [`${p}keystrokeBlockMs`]: median(blocks),
      [`${p}keystrokeBlockWorstMs`]: Math.max(...blocks),
      [`${p}keystrokeSettleMs`]: median(settles),
      [`${p}scrollFps`]: scroll.fps,
      [`${p}scrollLongestFrameMs`]: scroll.longest,
      [`${p}heapStartMB`]: heapStartMB,
      [`${p}heapAfterFiltersMB`]: heapAfterFiltersMB,
      [`${p}saveHostMs`]: saveHostMs,
      displayFps: display.fps,
    },
    window,
  };
}

// --------------------------------------------------------------- terminals

/** The bytes `lines <n>` prints: `line <k>` and CR LF for each k. */
function linesBytes(n) {
  let bytes = 0;
  for (let k = 1; k <= n; k++) bytes += 5 + String(k).length + 2;
  return bytes;
}

/** The session terminal of pane `pane` (a `.slot[data-pane]`). */
const slotOf = (pane) => `.slot[data-tab][data-pane="${pane}"]`;

/** Opens a quick connection in the active pane `pane` and waits for its
 * prompt. */
async function quickConnect(client, pane) {
  await until("the quick-connect form", () =>
    client.evaluate(
      `!!document.querySelector(".slot.connect input[name=host]")`,
    ),
  );
  await client.evaluate(`(() => {
    const form = document.querySelector(".slot.connect input[name=host]").form;
    const fields = { host: "127.0.0.1", port: "${SSH_PORT}", username: "${USERNAME}", password: ${JSON.stringify(PASSWORD)} };
    for (const [name, value] of Object.entries(fields)) {
      const input = form.querySelector("[name=" + name + "]");
      input.value = value;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    form.requestSubmit();
  })()`);
  await until(
    `the prompt in pane ${pane}`,
    () =>
      client.evaluate(`(() => {
        // The test server's key is new each time it starts: remembered once.
        const trust = document.querySelector("[data-host-key=first-use] [data-decision=trustAndRemember]:not(:disabled)");
        if (trust) { trust.click(); return false; }
        const terminal = document.querySelector(${JSON.stringify(`${slotOf(pane)} .terminal`)})?.xterm;
        if (!terminal) return false;
        const buffer = terminal.buffer.active;
        // A narrow pane shows the prompt over several rows: joined first.
        let line = "";
        for (let y = buffer.length - 1; y >= Math.max(0, buffer.length - terminal.rows); y--) {
          const row = buffer.getLine(y);
          if (!row) continue;
          line = row.translateToString(true) + line;
          if (row.isWrapped) continue;
          if (line.startsWith(${JSON.stringify(PROMPT)})) return true;
          line = "";
        }
        return false;
      })()`),
    30_000,
  );
}

/**
 * Types `lines <n>` in the terminals of `panes` at once and resolves to the
 * time until every one has drawn its last line, and the frames meanwhile.
 */
function streamLines(client, panes, n) {
  return client.evaluate(`(async () => {
    const m = window.__measure;
    const terminals = ${JSON.stringify(panes.map(slotOf))}.map(
      (slot) => document.querySelector(slot + " .terminal").xterm,
    );
    const target = "line ${n}";
    const done = (terminal) => {
      const buffer = terminal.buffer.active;
      for (let y = buffer.length - 1; y >= Math.max(0, buffer.length - 5); y--) {
        if (buffer.getLine(y)?.translateToString(true).trim() === target) return true;
      }
      return false;
    };
    for (const terminal of terminals) terminal.clear();
    // Key by key, as typed: text with an Enter in one piece is a paste, and
    // the app asks before it sends one. Enter comes last, when the time starts.
    for (const terminal of terminals)
      for (const key of "lines ${n}") terminal.input(key, true);
    await new Promise((resolve) => setTimeout(resolve, 500));
    await m.frame();
    const recorder = m.frames();
    const start = performance.now();
    const finished = terminals.map(
      (terminal) =>
        new Promise((resolve) => {
          const watch = terminal.onWriteParsed(() => {
            if (!done(terminal)) return;
            watch.dispose();
            // Drawn: the frame after the last line was parsed.
            requestAnimationFrame(() => resolve(performance.now()));
          });
        }),
    );
    for (const terminal of terminals) terminal.input("\\r", true);
    const timeout = new Promise((_, reject) =>
      setTimeout(() => reject(new Error("the output never ended")), 300000),
    );
    const ends = await Promise.race([Promise.all(finished), timeout]);
    recorder.stop();
    const end = Math.max(...ends);
    return { ms: end - start, frames: m.stats(recorder.times, start, end) };
  })()`);
}

const panesNow = (client) =>
  client.evaluate(
    `[...document.querySelectorAll(".pane[data-pane]")].map((p) => p.dataset.pane)`,
  );

/** The xterm.js terminal of pane `pane`, as an expression in the page. */
const terminalOf = (pane) =>
  `document.querySelector(${JSON.stringify(`${slotOf(pane)} .terminal`)}).xterm`;

/**
 * Launches the app with these preferences (written before, as the
 * Preferences view would leave them) and opens one session filling the
 * window's pane; resolves to the app, its page and the pane.
 */
async function oneTerminal(workspace, preferences) {
  const { app } = await startApp(dataFolder(workspace, preferences));
  const client = await connect();
  await until("the connect view", () =>
    client.evaluate(
      `!!document.querySelector(".slot.connect input[name=host]")`,
    ),
  );
  await client.evaluate(PAGE_HELPERS);
  await calibratePage(client);
  const [pane] = await panesNow(client);
  await quickConnect(client, pane);
  await sleep(500);
  return { app, client, pane };
}

/** Throughput with highlighting off, then on (a launch each), and a
 * 100,000-line scrollback (a launch of its own). */
async function measureOneTerminal(workspace) {
  const megabytes = linesBytes(THROUGHPUT_LINES) / 1024 / 1024;
  const throughput = async (highlighting) => {
    const { app, client, pane } = await oneTerminal(workspace, {
      highlighting,
    });
    const size = await client.evaluate(
      `[${terminalOf(pane)}.cols, ${terminalOf(pane)}.rows]`,
    );
    const window = await client.evaluate(
      `[innerWidth, innerHeight, devicePixelRatio]`,
    );
    const streamed = await streamLines(client, [pane], THROUGHPUT_LINES);
    await stopApp(app, client);
    return { ...streamed, size, window };
  };
  const plain = await throughput(false);
  const highlighted = await throughput(true);

  const { app, client, pane } = await oneTerminal(workspace, {
    scrollback: SCROLLBACK_LINES,
  });
  const filled = await streamLines(client, [pane], SCROLLBACK_LINES);
  const kept = await client.evaluate(
    `${terminalOf(pane)}.buffer.active.length`,
  );
  if (kept < SCROLLBACK_LINES) fail(`the scrollback kept ${kept} lines`);
  const heap = await heapMB(client);
  // From the top to the bottom, a screen a frame, for 3 s at most.
  const scroll = await client.evaluate(`(async () => {
    const m = window.__measure;
    const terminal = ${terminalOf(pane)};
    terminal.scrollToTop();
    await m.frame();
    await m.frame();
    const times = [];
    await new Promise((resolve) => {
      const tick = () => {
        const t = performance.now();
        times.push(t);
        terminal.scrollLines(terminal.rows);
        const buffer = terminal.buffer.active;
        if (t - times[0] < 3000 && buffer.viewportY < buffer.baseY) requestAnimationFrame(tick);
        else resolve();
      };
      requestAnimationFrame(tick);
    });
    return m.stats(times);
  })()`);
  await stopApp(app, client);
  return {
    "terminal.throughputMBps": megabytes / (plain.ms / 1000),
    "terminal.throughputLongestFrameMs": plain.frames.longest,
    "terminal.highlightThroughputMBps": megabytes / (highlighted.ms / 1000),
    "terminal.highlightLongestFrameMs": highlighted.frames.longest,
    "terminal.highlightFps": highlighted.frames.fps,
    "terminal.scrollback100kFillMs": filled.ms,
    "terminal.scrollback100kHeapMB": heap,
    "terminal.scrollback100kScrollFps": scroll.fps,
    "terminal.scrollback100kScrollLongestFrameMs": scroll.longest,
    terminalSize: plain.size,
    window: plain.window,
  };
}

/** Twenty panes (four columns of five), a session each, streaming at once. */
async function measureTwentyPanes(workspace) {
  const data = dataFolder(workspace);
  const { app } = await startApp(data);
  const client = await connect();
  await until("the connect view", () =>
    client.evaluate(
      `!!document.querySelector(".slot.connect input[name=host]")`,
    ),
  );
  await client.evaluate(PAGE_HELPERS);
  await calibratePage(client);
  const split = async (pane, direction) => {
    const before = await panesNow(client);
    await client.evaluate(
      `document.querySelector('[data-tab-bar="${pane}"] [data-split=${direction}]').click()`,
    );
    const after = await until(`the pane split ${direction}`, async () => {
      const now = await panesNow(client);
      return now.length > before.length && now;
    });
    return after.find((id) => !before.includes(id));
  };
  const [first] = await panesNow(client);
  // Each split halves a pane, so the widest and the tallest are split: four
  // columns of one width, each with panes as tall as five allow.
  const second = await split(first, "right");
  const columns = [
    first,
    await split(first, "right"),
    second,
    await split(second, "right"),
  ];
  for (const column of columns) {
    const heights = [column];
    for (let i = 1; i < PANES / 4; i++) {
      const tallest = heights.shift();
      heights.push(tallest, await split(tallest, "down"));
    }
  }
  const panes = await panesNow(client);
  if (panes.length !== PANES) fail(`${panes.length} panes instead of ${PANES}`);
  for (const pane of panes) {
    // A pane not active offers "Connect here"; the active one shows the
    // connect view already.
    await client.evaluate(
      `document.querySelector('.body[data-pane="${pane}"] .empty button')?.click()`,
    );
    await until(`pane ${pane} active`, () =>
      client.evaluate(
        `!document.querySelector('.body[data-pane="${pane}"] .empty')`,
      ),
    );
    await quickConnect(client, pane);
  }
  await sleep(1000);
  const renderers = await client.evaluate(`(() => {
    // xterm.js names its own element .terminal too: the session's holds it.
    const terminals = [...document.querySelectorAll(".slot[data-tab] .terminal")].filter((t) => t.xterm);
    // The DOM renderer draws rows as elements; the WebGL one, a canvas.
    const dom = terminals.filter((t) => t.querySelector(".xterm-rows")).length;
    return { webgl: terminals.length - dom, dom };
  })()`);
  const streamed = await streamLines(client, panes, PANE_LINES);
  await stopApp(app, client);
  const megabytes = (PANES * linesBytes(PANE_LINES)) / 1024 / 1024;
  return {
    "terminal.panes20Ms": streamed.ms,
    "terminal.panes20MBps": megabytes / (streamed.ms / 1000),
    "terminal.panes20Fps": streamed.frames.fps,
    "terminal.panes20LongestFrameMs": streamed.frames.longest,
    "terminal.panes20WebglCount": renderers.webgl,
    "terminal.panes20DomCount": renderers.dom,
  };
}

// ---------------------------------------------------------------- reporting

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2
    ? sorted[middle]
    : (sorted[middle - 1] + sorted[middle]) / 2;
}

const round = (value) =>
  Math.abs(value) >= 100 ? Math.round(value) : Math.round(value * 10) / 10;

/** How quiet a machine must be for its figures to be compared: median
 * processor use before the launches at most this, and no build running. */
const QUIET_CPU_PERCENT = 5;
/** The fewest runs a side needs for its range to mean something: two
 * sets of 3 samples of the same thing fall apart (one range wholly above
 * the other) one time in 10, two sets of 5 one time in 126. */
const MIN_RUNS_TO_JUDGE = 5;
/** How far the calibration loop may be off the other side's, as a share. */
const CALIBRATION_TOLERANCE = 0.1;

function machine(display) {
  const cpus = os.cpus();
  return {
    processor: cpus[0]?.model.trim() ?? "unknown",
    cores: cpus.length,
    memoryGB: Math.round(os.totalmem() / 1024 ** 3),
    system: `${os.type()} ${os.release()}`,
    window: display.window,
    refreshFps: display.fps === null ? null : Math.round(display.fps),
  };
}

/** Whether two display rates are the same one. A rate is measured, so the
 * same display gives 182 in one run and 184 in the next. */
function sameRate(a, b) {
  if (a === null || b === null) return a === b;
  return Math.abs(a - b) <= 0.03 * Math.max(a, b);
}

/** Whether two machines are the same for judging: processor, cores,
 * memory, the window's size and pixel ratio, the display's rate. */
function sameMachine(a, b) {
  return (
    !!a &&
    !!b &&
    a.processor === b.processor &&
    a.cores === b.cores &&
    a.memoryGB === b.memoryGB &&
    JSON.stringify(a.window) === JSON.stringify(b.window) &&
    sameRate(a.refreshFps, b.refreshFps)
  );
}

/** What the build is made from: a change elsewhere (scripts, docs) does
 * not change what is measured. */
const BUILD_SOURCES = [
  "crates",
  "src",
  "src-tauri",
  "index.html",
  "package.json",
  "package-lock.json",
  "Cargo.toml",
  "Cargo.lock",
  "vite.config.ts",
  "svelte.config.js",
  "tsconfig.json",
];

const git = (args) =>
  spawnSync("git", args, { encoding: "utf8" }).stdout?.trim() ?? "";

/**
 * The app measured: its file's size, time and digest (the same digest is
 * the same build), and, for this checkout's own build, the commit with
 * `+changes` when a build source differs from it (scripts and docs do not
 * count) and whether the file is older than its sources' last commit.
 */
function buildOf(folder, own) {
  const file = join(folder, "enodix.exe");
  const bytes = readFileSync(file);
  const { mtime, size } = statSync(file);
  const build = {
    file,
    size,
    modified: mtime.toISOString(),
    sha256: createHash("sha256").update(bytes).digest("hex").slice(0, 16),
  };
  if (own) {
    const head = git(["rev-parse", "--short", "HEAD"]);
    const changed = git(["status", "--porcelain", "--", ...BUILD_SOURCES])
      .split("\n")
      .filter(Boolean)
      .map((line) => line.slice(3));
    build.commit = changed.length > 0 ? `${head}+changes` : head;
    if (changed.length > 0) build.changed = changed;
    const sources = Number(
      git(["log", "-1", "--format=%ct", "--", ...BUILD_SOURCES]),
    );
    build.olderThanSources = mtime.getTime() / 1000 < sources;
  }
  return build;
}

/** A side's figures: medians, the range of the runs, and its conditions. */
function summarize(sideData) {
  const metrics = {};
  const spread = {};
  for (const [name, values] of Object.entries(sideData.samples)) {
    metrics[name] = round(median(values));
    spread[name] = [round(Math.min(...values)), round(Math.max(...values))];
  }
  const { cpu, builds, node, page } = sideData.conditions;
  return {
    metrics,
    spread,
    conditions: {
      backgroundCpuPercent: round(median(cpu)),
      backgroundCpuPercentMax: round(Math.max(...cpu)),
      buildProcessesMax: Math.max(...builds),
      calibrationNodeMs: round(median(node)),
      calibrationPageMs: page.length > 0 ? round(median(page)) : null,
    },
  };
}

/** Why `conditions` are not quiet enough to compare with a baseline. */
function noisy(conditions) {
  const reasons = [];
  if (!conditions) return ["no conditions recorded"];
  if (conditions.backgroundCpuPercent > QUIET_CPU_PERCENT) {
    reasons.push(
      `processors ${conditions.backgroundCpuPercent}% busy before the launches (at most ${QUIET_CPU_PERCENT}%)`,
    );
  }
  if (conditions.buildProcessesMax > 0) {
    reasons.push(
      `${conditions.buildProcessesMax} build processes running (none allowed)`,
    );
  }
  return reasons;
}

/** Why two sides' calibration loops say they ran at different speeds. */
function calibrationApart(a, b) {
  const reasons = [];
  for (const key of ["calibrationNodeMs", "calibrationPageMs"]) {
    const x = a?.[key];
    const y = b?.[key];
    if (x && y && Math.abs(x / y - 1) > CALIBRATION_TOLERANCE) {
      reasons.push(
        `${key} ${x} against ${y} (more than ${CALIBRATION_TOLERANCE * 100}% apart)`,
      );
    }
  }
  return reasons;
}

/**
 * Compares `now` with `before` (both summaries) figure by figure. A figure
 * is worse (or better) only when its median moved beyond the margin AND
 * the two sides' ranges do not overlap: the change is larger than the
 * runs' own scatter. Resolves to the figures found worse. Unless
 * `judging` (a comparison that is not valid, or a run that saves), no row
 * gets a verdict: the numbers only, so that nothing reads as worse or
 * better when it was not judged.
 */
function compare(now, before, labels, judging) {
  const rows = [];
  const regressions = [];
  const range = (spread) => (spread ? `${spread[0]}-${spread[1]}` : "");
  for (const [name, value] of Object.entries(now.metrics)) {
    const base = before?.metrics?.[name];
    const judge = judgeOf(name);
    const [low, high] = now.spread[name];
    const baseSpread = before?.spread?.[name];
    let verdict = "";
    if (base === undefined) verdict = "new";
    else if (judge) {
      const lower = judge.better === "lower";
      const beyond = lower
        ? value > base * (1 + judge.relative) + judge.absolute
        : value < base * (1 - judge.relative) - judge.absolute;
      const beyondBetter = lower
        ? value < base * (1 - judge.relative) - judge.absolute
        : value > base * (1 + judge.relative) + judge.absolute;
      // Without the baseline's range, its median stands for it.
      const [baseLow, baseHigh] = baseSpread ?? [base, base];
      const apartWorse = lower ? low > baseHigh : high < baseLow;
      const apartBetter = lower ? high < baseLow : low > baseHigh;
      if (beyond && apartWorse) verdict = "WORSE";
      else if (beyondBetter && apartBetter) verdict = "better";
      else verdict = "same";
      if (verdict === "WORSE") regressions.push(name);
    } else verdict = "kept";
    if (!judging) verdict = "";
    const change =
      base === undefined || base === 0
        ? ""
        : `${value >= base ? "+" : ""}${Math.round(((value - base) / base) * 100)}%`;
    const scatter =
      value === 0
        ? ""
        : `${Math.round(((high - low) / Math.abs(value)) * 100)}%`;
    rows.push([
      name,
      base === undefined ? "" : String(base),
      range(baseSpread),
      String(value),
      range(now.spread[name]),
      scatter,
      change,
      verdict,
    ]);
  }
  const header = [
    "figure",
    labels[0],
    "range",
    labels[1],
    "range",
    "spread",
    "change",
    "",
  ];
  const widths = header.map((cell, i) =>
    Math.max(cell.length, ...rows.map((row) => row[i].length)),
  );
  console.log("");
  console.log(header.map((cell, i) => cell.padEnd(widths[i])).join("  "));
  for (const row of rows) {
    console.log(
      row
        .map((cell, i) =>
          i === 0 || i === 7
            ? cell.padEnd(widths[i])
            : cell.padStart(widths[i]),
        )
        .join("  "),
    );
  }
  return regressions;
}

const describe = (conditions) =>
  `processors ${conditions.backgroundCpuPercent}% busy (max ${conditions.backgroundCpuPercentMax}%), ` +
  `${conditions.buildProcessesMax} build processes at most, calibration ` +
  `${conditions.calibrationNodeMs} ms here / ${conditions.calibrationPageMs} ms in the page`;

// --------------------------------------------------------------------- main

/** Exit code of a run that could not judge (a busy machine, another
 * machine, calibrations apart): neither a pass nor a regression. */
const NOT_JUDGED = 3;

async function main() {
  const options = parseArguments(process.argv.slice(2));
  keepFolders = options.keep;
  if (process.platform !== "win32")
    fail("Windows only (WebView2's DevTools port)");
  const sides = [];
  if (options.against) {
    sides.push({ label: "reference", folder: options.against, own: false });
  }
  sides.push({ label: "this build", folder: APP_FOLDER, own: true });
  for (const one of sides) {
    if (!existsSync(join(one.folder, "enodix.exe"))) {
      fail(
        `no ${join(one.folder, "enodix.exe")}${one.own ? ": run npm run app:build first" : ""}`,
      );
    }
    one.build = buildOf(one.folder, one.own);
    one.samples = {};
    one.conditions = conditionsOf();
  }
  const own = sides.at(-1);
  if (own.build.olderThanSources) {
    console.log(
      `WARNING: ${own.build.file} is older than the last commit of its sources: build it again (npm run app:build)`,
    );
  }
  if (own.build.changed) {
    console.log(
      `note: the build's sources differ from ${own.build.commit.replace("+changes", "")}: ${own.build.changed.join(", ")}`,
    );
  }
  if (options.against && own.build.sha256 === sides[0].build.sha256) {
    console.log("note: the reference is the same file as this build");
  }

  userData = temporaryFolder("enodix-measure-webview-");
  await startServer();
  const size = `${options.hosts}x${options.folders}`;
  const keep = (metrics) => {
    for (const [name, value] of Object.entries(metrics)) {
      if (typeof value === "number") (side.samples[name] ??= []).push(value);
    }
  };
  const display = { window: null, fps: null };
  const hostsWorkspace = options.parts.includes("hosts")
    ? (() => {
        const started = performance.now();
        const workspace = generateWorkspace(options.hosts, options.folders);
        console.log(
          `workspace: ${options.hosts} hosts in ${options.folders} folders, made in ${Math.round(performance.now() - started)} ms`,
        );
        return workspace;
      })()
    : null;
  const terminalWorkspace = generateWorkspace(1, 1);

  // A first launch of each build, not counted: WebView2 makes its data
  // folder and the system caches the files, as on any start but the very
  // first. Its conditions are not kept either.
  for (const one of sides) {
    side = { ...one, conditions: conditionsOf() };
    const { app } = await startApp(
      dataFolder(hostsWorkspace ?? terminalWorkspace),
    );
    const client = await connect();
    await until(
      "the app",
      () =>
        client.evaluate(
          `!!document.querySelector('nav [data-item=folder], .slot.connect input[name=host]')`,
        ),
      120_000,
    );
    await stopApp(app, client);
  }

  // The builds take turns, in an order that turns round every run (A B,
  // B A, ...), so that a load that rises or falls weighs on both alike.
  for (let run = 1; run <= options.runs; run++) {
    const order = run % 2 ? sides : [...sides].reverse();
    for (const one of order) {
      side = one;
      const label = sides.length > 1 ? ` (${one.label})` : "";
      if (hostsWorkspace) {
        const { metrics, window } = await measureHosts(hostsWorkspace, size);
        display.window = window;
        keep(metrics);
        console.log(
          `hosts run ${run}${label}: ${JSON.stringify(metrics, (_, v) => (typeof v === "number" ? round(v) : v))}`,
        );
      }
      if (options.parts.includes("terminal")) {
        const single = await measureOneTerminal(terminalWorkspace);
        display.window ??= single.window;
        const many = await measureTwentyPanes(terminalWorkspace);
        const metrics = { ...single, ...many };
        keep(metrics);
        console.log(
          `terminal run ${run}${label}: ${JSON.stringify(metrics, (_, v) => (typeof v === "number" ? round(v) : v))}`,
        );
      }
    }
  }

  for (const one of sides) one.summary = summarize(one);
  display.fps = own.summary.metrics.displayFps ?? null;
  const result = {
    date: new Date().toISOString().slice(0, 10),
    runs: options.runs,
    machine: machine(display),
    build: own.build,
    conditions: own.summary.conditions,
    metrics: own.summary.metrics,
    spread: own.summary.spread,
  };
  if (options.against) {
    result.reference = {
      build: sides[0].build,
      conditions: sides[0].summary.conditions,
      metrics: sides[0].summary.metrics,
      spread: sides[0].summary.spread,
    };
  }
  mkdirSync(join("target", "measure"), { recursive: true });
  writeFileSync(
    join("target", "measure", "last.json"),
    `${JSON.stringify(result, null, 2)}\n`,
  );

  // What it is compared with: the reference measured alongside, or the
  // baseline file.
  let before;
  let labels;
  const unjudged = [];
  if (options.runs < MIN_RUNS_TO_JUDGE) {
    unjudged.push(
      `${options.runs} runs: at least ${MIN_RUNS_TO_JUDGE} are needed for the ranges to mean anything`,
    );
  }
  if (options.against) {
    before = sides[0].summary;
    labels = ["reference", "this"];
    unjudged.push(
      ...calibrationApart(own.summary.conditions, before.conditions).map(
        (reason) => `the two builds ran at different speeds: ${reason}`,
      ),
    );
  } else {
    const baseline = existsSync(options.baseline)
      ? JSON.parse(readFileSync(options.baseline, "utf8"))
      : null;
    before = baseline;
    labels = ["baseline", "now"];
    if (!baseline) unjudged.push(`no baseline in ${options.baseline}`);
    else {
      if (!sameMachine(baseline.machine, result.machine)) {
        unjudged.push("the baseline was made on another machine or display");
      }
      unjudged.push(
        ...noisy(result.conditions).map((reason) => `this run: ${reason}`),
        ...noisy(baseline.conditions).map(
          (reason) => `the baseline: ${reason}`,
        ),
        ...calibrationApart(result.conditions, baseline.conditions).map(
          (reason) =>
            `this machine runs at another speed than the baseline's: ${reason}`,
        ),
      );
    }
  }
  const judging = !options.save && (unjudged.length === 0 || options.strict);
  const regressions = compare(result, before, labels, judging);
  console.log("");
  for (const one of sides) {
    console.log(`${one.label}: ${describe(one.summary.conditions)}`);
  }
  if (!options.against && before?.conditions) {
    console.log(`baseline: ${describe(before.conditions)}`);
  }
  console.log(`written to ${join("target", "measure", "last.json")}`);

  if (options.save) {
    const quiet = noisy(result.conditions);
    if (quiet.length > 0 && !options.force) {
      console.log(
        `NOT SAVED: the machine was not quiet (${quiet.join("; ")}); --force saves anyway`,
      );
      cleanUp();
      process.exit(NOT_JUDGED);
    }
    const baseline = existsSync(options.baseline)
      ? JSON.parse(readFileSync(options.baseline, "utf8"))
      : null;
    const keepOld = sameMachine(baseline?.machine, result.machine);
    const merged = {
      ...result,
      metrics: { ...(keepOld ? baseline.metrics : {}), ...result.metrics },
      spread: { ...(keepOld ? baseline.spread : {}), ...result.spread },
    };
    delete merged.reference;
    // Never without a word: a part that was not measured is guarded by nothing.
    const dropped = Object.keys(baseline?.metrics ?? {}).filter(
      (name) => !(name in merged.metrics),
    );
    if (dropped.length > 0) {
      console.log(
        `the old baseline is of another machine or display; dropped with it, as they were not measured now: ${dropped.join(", ")}`,
      );
    }
    writeFileSync(options.baseline, `${JSON.stringify(merged, null, 2)}\n`);
    console.log(`saved as the baseline in ${options.baseline}`);
  }
  cleanUp();
  if (options.save) return;
  if (unjudged.length > 0 && !options.strict) {
    console.log("NOT JUDGED (compared, not judged; --strict to judge anyway):");
    for (const reason of unjudged) console.log(`  - ${reason}`);
    process.exit(NOT_JUDGED);
  }
  if (regressions.length > 0) {
    console.log(
      `WORSE beyond the margin and the runs' spread: ${regressions.join(", ")}`,
    );
    process.exit(1);
  }
  console.log("nothing worse beyond the margin and the runs' spread");
}

main().catch((error) => fail(error.stack ?? String(error)));
