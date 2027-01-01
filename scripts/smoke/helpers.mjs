// What the areas of the end-to-end smoke test (scripts/smoke.mjs) share: the
// ports and folders of a run, the servers and the app it starts, the watch on
// the app's connections, and how a page is read, clicked and waited for.

import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { createServer as createTlsServer } from "node:https";
import { createServer as createTcpServer } from "node:net";
import { tmpdir as osTmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  netLogArguments,
  netLogProblems,
  watchConnections,
} from "../connections.mjs";

/** The built app's folder (see the top). */
export const APP_FOLDER =
  process.env.SMOKE_APP_FOLDER || join("target", "release");

export const SSH_PORT = 22722;

// A second test server, restricted to an old device's algorithms.
export const OLD_DEVICE_PORT = 22723;

// The test telnet device (same username and password, asked in the terminal).
export const TELNET_PORT = 22724;

// The device-mode SSH server (prompt `lab-r1# `), for jobs.
export const DEVICE_PORT = 22725;

// A server with SCP only, no SFTP (#106), serving `scpFolder`.
export const SCP_PORT = 22726;

// A server that sends an SSH login banner before the login (#134).
export const BANNER_PORT = 22727;

// A stand-in device offering only algorithms the app lacks (MD5 MACs), whose
// failure card offers the system's ssh client.
export const UNSUPPORTED_PORT = 22728;

// A device whose group exchange sends a 1024-bit group (#83), refused even
// with legacy crypto on.
export const SMALL_GROUP_PORT = 22730;

// The test telnet device over TLS, with a self-signed certificate (#133).
export const TELNET_TLS_PORT = 22731;

// The same device over TLS, its certificate signed by a CA the test server
// makes and writes to `labCaFile` (#133), for the workspace's CA file.
export const TELNET_TLS_CA_PORT = 22732;

// Where a workspace host's local port forward listens (the test's own).
export const FORWARD_PORT = 22729;

export const DEVTOOLS_PORT = 9333;

// A port of this computer nobody listens on, for the refused connection.
export const CLOSED_PORT = 1;

export const USERNAME = "engineer";

export const PASSWORD = "correct horse";

// The test server's user who also needs a one-time code, and the code.
export const OTP_USERNAME = "engineer-otp";

export const ONE_TIME_CODE = "424242";

// The test server's SSH agent, which the app reaches through SSH_AUTH_SOCK:
// the user's own agent is never used.
export const AGENT_PIPE = String.raw`\\.\pipe\enodix-smoke-agent-${process.pid}`;

export const TIMEOUT_MS = 15000;

/** The session the keyboard goes to: the one the active pane shows. */
export const SHOWN_SESSION = ".slot[data-active]";

/** The Preferences view, which opens as a tab (#68). */
export const PREFERENCES = "[data-view=preferences]";

/** The job tab on screen (#69): a job from its choice of snippet or script
 * to its results. */
export const JOB_TAB = ".slot.view:not([hidden]) [data-view=job]";

/** The kept run's tab on screen (#69). */
export const RUN_TAB = ".slot.view:not([hidden]) [data-view=run]";

/** The Jobs side view (#69): running jobs, saved jobs, past runs. */
export const JOBS_SIDE = "[data-side-view=jobs]";

/**
 * The folder the logs of the workspace whose folder is called `name` go
 * to, below the log folder `logs` (#151): its name and a short form of its
 * id. Fails when there is none, or more than one.
 */
export function workspaceLogs(logs, name) {
  const base = join(logs, "workspaces");
  const found = existsSync(base)
    ? readdirSync(base).filter((entry) => entry.startsWith(`${name}-`))
    : [];
  if (found.length !== 1) {
    fail(`logs of ${name} in ${base}: ${JSON.stringify(found)}`);
  }
  return join(base, found[0]);
}

/** Opens Preferences from the rail (a tab; its own if open) and waits for
 * it to be on screen. */
export async function openPreferences(evaluate) {
  // The tab shown before, which closing Preferences shows again (else the
  // pane would show the tab beside it).
  await evaluate(`(() => {
    const shown = document.querySelector("${SHOWN_SESSION}");
    if (shown && !document.querySelector("[data-view=preferences]"))
      window.smokeBeforePreferences = shown.dataset.tab;
  })()`);
  await mouseClick(evaluate, `[data-open-preferences]`);
  await until("the Preferences tab", () =>
    evaluate(`(() => {
      const view = document.querySelector(${JSON.stringify(PREFERENCES)});
      return !!view && !view.closest("[hidden]");
    })()`),
  );
}

/** Closes the Preferences tab and shows again the session shown before
 * it opened (the core shows the closed tab's neighbour). */
export async function closePreferences(evaluate) {
  await mouseClickIfThere(
    evaluate,
    "[data-tab-view=preferences] [data-tab-close]",
  );
  await until(
    "the Preferences tab closed",
    async () =>
      !(await evaluate(
        `!!document.querySelector(${JSON.stringify(PREFERENCES)})`,
      )),
  );
  const before = await evaluate(`(() => {
    const before = window.smokeBeforePreferences;
    window.smokeBeforePreferences = undefined;
    return before ?? null;
  })()`);
  if (before === null) return;
  const tab = `[data-tab-bar] [data-tab="${before}"]`;
  await mouseClickIfThere(evaluate, tab);
  await until("the tab shown before Preferences", () =>
    evaluate(`(() => {
      const tab = document.querySelector('${tab}');
      return !tab || tab.getAttribute("aria-selected") === "true";
    })()`),
  );
}

/** Presses `key` in the page with real input events (Escape, Enter,
 * arrows: `code` is the key's name for all of these). */
export async function pressKey(evaluate, key, code = key, modifiers = 0) {
  const codes = {
    Escape: 27,
    Enter: 13,
    " ": 32,
    ArrowDown: 40,
    ArrowUp: 38,
    Home: 36,
    End: 35,
    Tab: 9,
    F5: 116,
  };
  const press = {
    key,
    code: code === " " ? "Space" : code,
    windowsVirtualKeyCode: codes[key] ?? key.toUpperCase().charCodeAt(0),
    modifiers,
  };
  // A key that types (Enter, Space) carries its text, as the browser's own.
  const text = key === "Enter" ? "\r" : key === " " ? " " : undefined;
  await evaluate.devtools.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    ...press,
    ...(text ? { text } : {}),
  });
  await evaluate.devtools.send("Input.dispatchKeyEvent", {
    type: "keyUp",
    ...press,
  });
}

/** The entry `id` of the menu on screen, whatever it is a menu of. */
const ENTRY = (id) => `[role=menu] [data-row="${id}"]`;

/** The lists behind an entry, and what each holds (src/lib/itemMenus.ts). */
const SECOND_MENUS = {
  "more-jobs": [
    "run-script",
    "send-file",
    "fetch-file",
    "enrich",
    "neighbours",
  ],
  import: [
    "import-csv",
    "import-nornir",
    "import-ssh-config",
    "import-securecrt",
    "import-mobaxterm",
    "import-putty",
  ],
};

/** Clicks the entry `id` of the menu on screen with the mouse, opening the
 * second list it stands in when it is not in the menu itself. */
export async function clickEntry(evaluate, id) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const behind = Object.keys(SECOND_MENUS).find((each) =>
    SECOND_MENUS[each].includes(id),
  );
  // An entry that depends on the host's settings (Files: SSH only) is added
  // once they are resolved, a moment after the menu shows.
  const where = await until(`${id} in the menu`, async () => {
    if (await exists(ENTRY(id))) return "first";
    return behind && (await exists(ENTRY(behind))) ? "second" : null;
  });
  if (where === "second") {
    const entry = `[data-second-menu] [data-row="${id}"]`;
    await mouseClick(evaluate, ENTRY(behind));
    await until(`${id} behind ${behind}`, () => exists(entry));
    await mouseClick(evaluate, entry);
  } else {
    await mouseClick(evaluate, ENTRY(id));
  }
  await until(
    `the menu closed after ${id}`,
    async () => !(await exists("[role=menu]")),
  );
}

/** Opens the menu of the button `trigger` with the mouse, unless it is
 * open. */
export async function openMenuOf(evaluate, trigger) {
  const button = JSON.stringify(trigger);
  await until(`the menu button ${trigger}`, () =>
    evaluate(`!!document.querySelector(${button})`),
  );
  const open = () =>
    evaluate(
      `document.querySelector(${button})?.getAttribute("aria-expanded") === "true"`,
    );
  if (!(await open())) await mouseClick(evaluate, trigger);
  await until(`the menu of ${trigger} open`, open);
}

/** Chooses the entry `id` from the menu of the button `trigger`. */
export async function chooseEntry(evaluate, trigger, id) {
  await openMenuOf(evaluate, trigger);
  await clickEntry(evaluate, id);
}

/** The "…" of the host's header under `scope` (the details sheet). */
const hostMenu = (scope) => `${scope} [data-host-menu]`;

/** Whether the host's menu offers the action `id` (files, session-logs…)
 * itself: opens it, looks, and closes it again. */
export async function hostActionOffered(evaluate, id, scope = ".side") {
  await openMenuOf(evaluate, hostMenu(scope));
  const offered = await evaluate(
    `!!document.querySelector(${JSON.stringify(ENTRY(id))})`,
  );
  await pressKey(evaluate, "Escape");
  await until(
    "the host's menu closed",
    async () => !(await evaluate(`!!document.querySelector("[role=menu]")`)),
  );
  return offered;
}

/** Runs the action `id` of the host's menu under `scope`. */
export const hostAction = (evaluate, id, scope = ".side") =>
  chooseEntry(evaluate, hostMenu(scope), id);

/** Runs the action `id` of the selected folder's menu in its sheet. */
export const folderAction = (evaluate, id) =>
  chooseEntry(evaluate, ".side [data-folder-menu]", id);

/** The host editor tab (#10) on screen. */
export const HOST_EDITOR = ".slot.view:not([hidden]) [data-view=host]";

/**
 * Opens the host editor tab on the host shown in the details sheet, by the
 * sheet's Edit host button, and waits for its fields. Remembers the tab
 * shown before, which `closeHostEditor` shows again.
 */
export async function openHostEditor(evaluate) {
  const shown = `!!document.querySelector(${JSON.stringify(HOST_EDITOR)})`;
  if (await evaluate(shown)) return;
  await evaluate(`(() => {
    const shown = document.querySelector("${SHOWN_SESSION}");
    if (shown && !document.querySelector("[data-view=host]"))
      window.smokeBeforeHostEditor = shown.dataset.tab;
  })()`);
  await showDetails(evaluate);
  await until("the sheet's Edit host button", () =>
    evaluate(
      `!!document.querySelector("[data-details-sheet=host] [data-details-edit]")`,
    ),
  );
  await mouseClick(evaluate, "[data-details-sheet=host] [data-details-edit]");
  await until("the host editor tab", () => evaluate(shown));
  await until("the host editor's fields", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=name]`)})`,
    ),
  );
}

/** The host editor's count of unsaved changes. */
export const unsavedCount = (evaluate) =>
  evaluate(
    `Number(document.querySelector(${JSON.stringify(`${HOST_EDITOR} [data-unsaved-count]`)})?.dataset.unsavedCount ?? NaN)`,
  );

/** Sets the field `selector` of the host editor to `value` as typing and
 * leaving it does (an unsaved edit, not yet in the host's file). */
export async function editHostField(evaluate, selector, value) {
  await until(`the host editor's ${selector}`, () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${HOST_EDITOR} ${selector}`)})`,
    ),
  );
  await evaluate(`(() => {
    const input = document.querySelector(${JSON.stringify(`${HOST_EDITOR} ${selector}`)});
    input.value = ${JSON.stringify(value)};
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
}

/** Clicks the host editor's Save and waits for the file to be written
 * (no unsaved changes left); fails with the editor's error if it shows
 * one. */
export async function saveHostEdits(evaluate) {
  await until(
    "the edit counted as unsaved",
    async () => (await unsavedCount(evaluate)) > 0,
  );
  await mouseClick(evaluate, `${HOST_EDITOR} [data-host-save]`);
  await until("the host editor saved", async () => {
    const error = await evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [data-host-save-error]`)})?.textContent ?? null`,
    );
    if (error) fail(`the host editor did not save: ${error}`);
    return (await unsavedCount(evaluate)) === 0;
  });
}

/** Closes the host editor tab (nothing unsaved) and shows again the tab
 * shown before it opened. */
export async function closeHostEditor(evaluate) {
  await mouseClickIfThere(evaluate, "[data-tab-view=host] [data-tab-close]");
  await until(
    "the host editor tab closed",
    async () =>
      !(await evaluate(`!!document.querySelector("[data-view=host]")`)),
  );
  const before = await evaluate(`(() => {
    const before = window.smokeBeforeHostEditor;
    window.smokeBeforeHostEditor = undefined;
    return before ?? null;
  })()`);
  if (before === null) return;
  const tab = `[data-tab-bar] [data-tab="${before}"]`;
  await mouseClickIfThere(evaluate, tab);
  await until("the tab shown before the host editor", () =>
    evaluate(`(() => {
      const tab = document.querySelector('${tab}');
      return !tab || tab.getAttribute("aria-selected") === "true";
    })()`),
  );
}

/** Edits fields of the selected host in the host editor tab (`fields`:
 * [selector, value] pairs), saves them to the host's file, and closes the
 * tab (the sheet and the tab shown before stay as they were). */
export async function editHost(evaluate, fields) {
  await openHostEditor(evaluate);
  for (const [selector, value] of fields) {
    await editHostField(evaluate, selector, value);
  }
  await saveHostEdits(evaluate);
  await closeHostEditor(evaluate);
}

export const children = [];

/** Every copy of the app started, and the network log of each one's
 * WebView2 (#115). */
export const apps = [];

export const netLogs = { file: "", copies: 0, found: [] };

/** The watch on the app's connections over the whole run (#115). */
export let connections = null;

/** Watches every connection of the app's processes from here on: only the
 * test's own servers on this computer may be reached (#115). */
export async function startWatching() {
  connections = await watchConnections({
    ports: [
      SSH_PORT,
      OLD_DEVICE_PORT,
      TELNET_PORT,
      DEVICE_PORT,
      SCP_PORT,
      BANNER_PORT,
      UNSUPPORTED_PORT,
      SMALL_GROUP_PORT,
      FORWARD_PORT,
      DEVTOOLS_PORT,
      CLOSED_PORT,
      Number(new URL(releaseServer.url).port),
    ],
  });
  // Where the test could not listen on the page port, WebView2's
  // preconnect goes to whoever does, or to nobody: let through unjudged.
  if (pagePorts.clear.listening.length < 2) connections.allow(CLEAR_PORT);
  if (pagePorts.tls.listening.length < 2) connections.allow(TLS_PORT);
}

// The temp folder by its long name: on a CI runner it is given as RUNNER~1, and the
// app reports the long path (a workspace's own path is compared with it).
export const tmpdir = () => realpathSync.native(osTmpdir());

export const userData = join(
  tmpdir(),
  `enodix-smoke-${randomBytes(6).toString("hex")}`,
);

// The app's own data folder, listing workspaces but none to reopen, so the
// first window is the welcome view.
export const appData = join(userData, "app-data");

export const workspace = join(userData, "smoke-workspace");

// A workspace on the list whose folder is gone (marked in the welcome view).
export const goneWorkspace = join(userData, "gone-workspace");

// Where the app writes the web links it would open in the browser (the
// smoke test never starts a browser).
export const openedLinks = join(userData, "opened-links.txt");

// Stands for the computer's policy (#176) in every copy of the app. Neither
// the file nor its folder is there but while `organisationPolicy` runs.
export const policyFile = join(userData, "policy", "policy.yaml");

/** The folder the test SSH server serves over SFTP, as `/` (#103). */
export const sftpFolder = join(userData, "sftp");

/** The folder the SCP-only server serves, as `/` (#106). */
export const scpFolder = join(userData, "scp");

/** The CA the test server signs its second TLS device's certificate with. */
export const labCaFile = join(userData, "lab-ca.pem");

/** The test server's client key, encrypted, and its passphrase (#121). */
export const encryptedKey = join(userData, "encrypted_key");

// Beside the built program, the first makes the app an installed copy (the
// installer writes its uninstaller there; the smoke's is an empty file,
// never run), the second a portable one (the release script puts it in the
// portable zip). The first launch is "installed", the restart "portable".
export const INSTALLED_MARKER = join(APP_FOLDER, "uninstall.exe");

export const PORTABLE_MARKER = join(APP_FOLDER, "portable.txt");

// The release the smoke's own release server announces.
export const NEWER_VERSION = "99.0.0";

export const RELEASE_PAGE = `https://example.invalid/enodix/releases/tag/v${NEWER_VERSION}`;

/** The local release server (the app is pointed at it through
 * ENODIX_UPDATE_ENDPOINT): no real server is ever asked. */
export const releaseServer = { url: "", requests: 0, close: () => {} };

export function startReleaseServer() {
  const manifest = JSON.stringify({
    version: NEWER_VERSION,
    notes: "Smoke release.",
    pub_date: "2026-11-01T10:00:00Z",
    page: RELEASE_PAGE,
    platforms: {
      "windows-x86_64": {
        signature: "bm90IGEgc2lnbmF0dXJl",
        url: "https://example.invalid/enodix-setup.exe",
      },
    },
  });
  const server = createServer((request, response) => {
    releaseServer.requests += 1;
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(manifest);
  });
  return new Promise((resolve) =>
    server.listen(0, "127.0.0.1", () => {
      releaseServer.url = `http://127.0.0.1:${server.address().port}/latest.json`;
      releaseServer.close = () => server.close();
      resolve();
    }),
  );
}

/** A workspace with one host (the test server, whose port its folder
 * sets, with a role of the workspace's own), a host whose role is not
 * defined, and one malformed file. */
export function createWorkspace() {
  mkdirSync(join(workspace, "Lab"), { recursive: true });
  writeFileSync(
    join(workspace, "_roles.yaml"),
    'lab_router:\n  name: Lab router\n  icon: router\n  color: "#ff8800"\n',
  );
  writeFileSync(
    join(workspace, "odd.yaml"),
    "address: 192.0.2.9\nrole: mainframe\n",
  );
  writeFileSync(
    join(workspace, "Lab", "_folder.yaml"),
    `description: Lab\nport: ${SSH_PORT}\n`,
  );
  writeFileSync(
    join(workspace, "Lab", "smoke-r1.yaml"),
    "name: smoke-r1\naddress: 127.0.0.1\nrole: lab_router\n",
  );
  writeFileSync(join(workspace, "broken.yaml"), "name: [\n");
  mkdirSync(appData);
  // JSON is valid YAML, and quotes the Windows path safely.
  writeFileSync(
    join(appData, "state.yaml"),
    JSON.stringify({ workspaces: [workspace, goneWorkspace] }),
  );
}

/** The headless binary the app build puts beside the app prints the smoke
 * workspace's inventory, its problem reported but not fatal. */
export function headlessInventory() {
  const result = spawnSync(
    join(APP_FOLDER, "enodix-cli.exe"),
    ["inventory", workspace, "--folder", "Lab"],
    { encoding: "utf8" },
  );
  if (result.error) fail(`enodix-cli did not start: ${result.error.message}`);
  if (result.status !== 0) {
    fail(`enodix-cli exited with ${result.status}: ${result.stderr}`);
  }
  const inventory = JSON.parse(result.stdout);
  const ids = inventory.hosts.map((host) => host.id).join(", ");
  if (ids !== "Lab/smoke-r1.yaml") fail(`enodix-cli exported ${ids}`);
  if (inventory.hosts[0].settings.port !== SSH_PORT) {
    fail(`enodix-cli gave port ${inventory.hosts[0].settings.port}`);
  }
  if (!inventory.problems.some((problem) => problem.file === "broken.yaml")) {
    fail("enodix-cli did not report broken.yaml");
  }
  if (!result.stderr.includes("warning: broken.yaml")) {
    fail(`enodix-cli did not warn about broken.yaml: ${result.stderr}`);
  }
  console.log("ok - the headless binary exports the inventory");
}

/**
 * The rows on screen of the session `slot` selects, read from xterm.js's
 * buffer (the WebGL renderer draws no text into the page).
 */
export function screenOf(evaluate, slot) {
  return evaluate(`(() => {
    const terminal = document.querySelector(${JSON.stringify(slot + " .terminal")})?.xterm;
    if (!terminal) return "";
    const buffer = terminal.buffer.active;
    let text = "";
    for (let y = buffer.viewportY; y < buffer.viewportY + terminal.rows; y++) {
      const line = buffer.getLine(y);
      if (!line) break;
      // A long line wrapped onto the next row reads as one.
      const separator = y === buffer.viewportY || line.isWrapped ? "" : String.fromCharCode(10);
      text += separator + line.translateToString(!buffer.getLine(y + 1)?.isWrapped);
    }
    return text;
  })()`);
}

export function fail(message) {
  throw new Error(message);
}

/**
 * Text on screen that does not stand out enough from what is behind it
 * (#79): WCAG AA, 4.5:1, or 3:1 for large text (24 px, or 18.66 px bold),
 * in each of the themes given (the page's theme attributes are changed and
 * put back at once, transitions off). Judged: every element
 * holding visible text and every filled field; not judged: terminals
 * (their colours are the device's), disabled controls (exempt in WCAG),
 * text over an image or gradient. The background is the element's own
 * and its ancestors' composited; opacity along the way dims the text.
 */
export const CONTRAST_PROBE = `((themes) => {
  const parse = (c) => {
    let m = /^rgba?\\(([^)]+)\\)$/.exec(c);
    if (m) {
      const p = m[1].split(/[\\s,\\/]+/).filter(Boolean).map(parseFloat);
      return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
    }
    m = /^color\\(srgb ([^)]+)\\)$/.exec(c);
    if (m) {
      const p = m[1].split(/[\\s\\/]+/).filter(Boolean).map(parseFloat);
      return [p[0] * 255, p[1] * 255, p[2] * 255, p.length > 3 ? p[3] : 1];
    }
    return null;
  };
  const over = (top, bottom) =>
    [0, 1, 2].map((i) => top[i] * top[3] + bottom[i] * (1 - top[3])).concat(1);
  const luminance = (c) => {
    const [r, g, b] = c.slice(0, 3).map((v) => {
      v /= 255;
      return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const ratio = (a, b) => {
    const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
    return (x + 0.05) / (y + 0.05);
  };
  const hex = (c) =>
    "#" + c.slice(0, 3).map((v) => Math.round(v).toString(16).padStart(2, "0")).join("");
  const describe = (element) => {
    const marks = [...element.attributes]
      .filter((a) => a.name.startsWith("data-") || a.name === "class" || a.name === "role")
      .slice(0, 3)
      .map((a) => "[" + a.name + "=" + a.value.slice(0, 40) + "]")
      .join("");
    const holder = element.closest("[data-view], [data-side-view], [data-dialog], [role=dialog], [role=alertdialog], header, nav, .slot");
    const where = holder && holder !== element
      ? holder.tagName.toLowerCase() + (holder.dataset.view ? "[data-view=" + holder.dataset.view + "]" : holder.dataset.sideView ? "[data-side-view=" + holder.dataset.sideView + "]" : "") + " "
      : "";
    const text = (element.value ?? element.textContent ?? "").trim().replace(/\\s+/g, " ").slice(0, 30);
    return where + element.tagName.toLowerCase() + marks + " " + JSON.stringify(text);
  };
  const judge = () => {
    // Styles and backgrounds are looked up once per element and theme.
    const styles = new Map();
    const styleOf = (e) => {
      let s = styles.get(e);
      if (!s) styles.set(e, (s = getComputedStyle(e)));
      return s;
    };
    const behinds = new Map();
    const opacities = new Map();
    const opacityOf = (e) => {
      if (!e) return 1;
      let o = opacities.get(e);
      if (o === undefined) {
        o = parseFloat(styleOf(e).opacity) * opacityOf(e.parentElement);
        opacities.set(e, o);
      }
      return o;
    };
    const rootColour = parse(getComputedStyle(document.documentElement).backgroundColor) ?? [255, 255, 255, 1];
    const background = (element) => {
      if (behinds.has(element)) return behinds.get(element);
      const layers = [];
      let image = false;
      for (let e = element; e; e = e.parentElement) {
        const s = styleOf(e);
        if (s.backgroundImage !== "none") {
          image = true;
          break;
        }
        if (s.backgroundImage !== "none") return null;
        const c = parse(s.backgroundColor);
        if (c && c[3] > 0) {
          layers.push(c);
          if (c[3] >= 1) break;
        }
      }
      let colour = rootColour[3] >= 1 ? rootColour : over(rootColour, [255, 255, 255, 1]);
      for (const layer of layers.reverse()) colour = over(layer, colour);
      if (image) colour = null;
      behinds.set(element, colour);
      return colour;
    };
    const elements = new Set();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node.textContent.trim() && node.parentElement) elements.add(node.parentElement);
    }
    for (const field of document.querySelectorAll("input, textarea, select")) {
      if (["checkbox", "radio", "range", "color", "hidden", "file"].includes(field.type)) continue;
      if (field.value) elements.add(field);
    }
    const found = [];
    for (const element of elements) {
      if (["SCRIPT", "STYLE", "OPTION", "TITLE", "NOSCRIPT", "DATALIST"].includes(element.tagName)) continue;
      if (element.closest(".xterm, [hidden], :disabled, [aria-disabled=true]")) continue;
      if (!element.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
      const box = element.getBoundingClientRect();
      if (box.width < 2 || box.height < 2) continue;
      const style = styleOf(element);
      const colour = parse(style.color);
      const behind = background(element);
      if (!colour || !behind) continue;
      const opacity = opacityOf(element);
      const shown = over([colour[0], colour[1], colour[2], colour[3] * opacity], behind);
      const size = parseFloat(style.fontSize);
      const large = size >= 24 || (size >= 18.66 && parseInt(style.fontWeight, 10) >= 700);
      const needed = large ? 3 : 4.5;
      const got = ratio(shown, behind);
      if (got < needed - 0.005) {
        found.push(describe(element) + ": " + hex(shown) + " on " + hex(behind) + " is " + got.toFixed(2) + ":1");
      }
    }
    return found;
  };
  const calm = document.createElement("style");
  calm.textContent = "*, *::before, *::after { transition: none !important; animation: none !important; }";
  document.head.append(calm);
  const { dataset } = document.documentElement;
  const { theme, palette } = dataset;
  const result = {};
  try {
    for (const [scheme, each] of themes) {
      dataset.theme = scheme;
      dataset.palette = each;
      result[each] = judge();
    }
  } finally {
    dataset.theme = theme;
    if (palette === undefined) delete dataset.palette;
    else dataset.palette = palette;
    calm.remove();
  }
  return result;
})`;

/** The two themes the app starts with, and all of them
 * (`src/lib/palettes.ts`). */
const DEFAULT_THEMES = [
  ["dark", "graphite"],
  ["light", "daylight"],
];
const EVERY_THEME = [
  ...DEFAULT_THEMES,
  ["dark", "dusk"],
  ["dark", "ember"],
  ["dark", "high-contrast"],
  ["dark", "nord"],
  ["dark", "gruvbox-dark"],
  ["dark", "dracula"],
  ["dark", "solarized-dark"],
  ["light", "fog"],
  ["light", "solarized-light"],
];

/** Contrast failures found so far, by theme and element, with where. */
export const contrastFailures = new Map();

/** Checks the contrast of what is on screen now in the two default themes
 * (#79), or in every one; failures are kept and reported together at the end of the run. */
export async function checkContrast(
  evaluate,
  where,
  { everyTheme = false } = {},
) {
  const themes = everyTheme ? EVERY_THEME : DEFAULT_THEMES;
  const found = await evaluate(`${CONTRAST_PROBE}(${JSON.stringify(themes)})`);
  for (const [theme, failures] of Object.entries(found ?? {})) {
    for (const failure of failures) {
      const key = `${theme}: ${failure}`;
      if (!contrastFailures.has(key)) contrastFailures.set(key, where);
    }
  }
}

/** The side view's width the sidePanels part leaves for the restart. */
export const SIDE_PANEL_WIDTH = 400;

/** The side view it leaves selected, for the restart to find. */
export const SIDE_VIEW_KEPT = "snippets";

/** Shows the side view `view` by its rail icon, unless it is shown. */
export async function showSideView(evaluate, view) {
  const shown = `!!document.querySelector("[data-side-view=${view}]")`;
  if (!(await evaluate(shown))) {
    await mouseClick(evaluate, `[data-rail=${view}]`);
  }
  await until(`the ${view} side view`, () => evaluate(shown));
  // Saved before going on, so that a restart finds it (hosts is the default).
  await until(`the ${view} side view saved`, () => {
    const file = join(appData, "preferences.yaml");
    const saved = existsSync(file)
      ? (/^side_view: *(\S+)/m.exec(readFileSync(file, "utf8"))?.[1] ?? "hosts")
      : "hosts";
    return saved === view;
  });
}

/** Puts the open session tab named `name` in front (a view tab, such as a
 * snippet's editor, may be): what follows the active pane (the Snippets
 * view's target, the button bar) then follows that session. */
export async function showSessionTab(evaluate, name) {
  const tab = await evaluate(`(() => {
    const tab = [...document.querySelectorAll("[role=tab]")].find(
      (candidate) =>
        candidate.querySelector("[data-tab-name]")?.textContent.trim() === ${JSON.stringify(name)},
    );
    return tab?.dataset.tab ?? null;
  })()`);
  if (tab === null) fail(`the session's tab (${name}) is not there`);
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${tab}"]`);
  await until(`the session's tab (${name}) shown`, () =>
    evaluate(
      `!!document.querySelector('.slot[data-tab="${tab}"][data-active]')`,
    ),
  );
}

/** Opens the details sheet on the tree's selection by its row's details
 * control, unless the sheet is open (it follows the selection). */
export async function showDetails(evaluate) {
  const open = `!!document.querySelector("[data-side-view=hosts] [data-details-sheet]")`;
  if (!(await evaluate(open))) {
    await mouseClickElement(
      evaluate,
      `document.querySelector("nav [data-item][aria-pressed=true], nav [data-item].selected")?.parentElement.querySelector(":scope > [data-row-details]")`,
      "the selected row's details control",
    );
  }
  await until("the details sheet", () => evaluate(open));
}

/** Opens the run `id` (else the first listed) from the Jobs side view in
 * its tab, then shows the Hosts view again; resolves to the run's id. */
export async function openRun(evaluate, id = null) {
  await showSideView(evaluate, "jobs");
  const row = id
    ? `${JOBS_SIDE} [data-run="${id}"]`
    : `${JOBS_SIDE} [data-run]`;
  const run = await until("the run listed", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(row)})?.dataset.run ?? null`,
    ),
  );
  await mouseClick(evaluate, row);
  await until("the run's tab", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${RUN_TAB} [data-run-details="${run}"]`)})`,
    ),
  );
  await showSideView(evaluate, "hosts");
  return run;
}

/** Closes, by its tab's close button, the tab whose slot holds (or is)
 * `selector`. */
export async function closeTabOf(evaluate, selector) {
  const tab = await evaluate(
    `document.querySelector(${JSON.stringify(selector)})?.closest(".slot")?.dataset.tab ?? null`,
  );
  if (tab === null) fail(`no tab holds ${selector}`);
  await mouseClick(
    evaluate,
    `[data-tab-bar] [data-tab="${tab}"] [data-tab-close]`,
  );
  await until(
    `the tab of ${selector} closed`,
    async () =>
      !(await evaluate(`!!document.querySelector('.slot[data-tab="${tab}"]')`)),
  );
}

/**
 * Types `typed` into the open form's empty field `field` of the view tab
 * `view` and closes the tab by its close button: the question about what is
 * not saved, named `form`, has Cancel focused; Cancel keeps the tab, the text
 * and the keyboard in the field, and Close tab closes it.
 */
export async function closeUnsavedForm(evaluate, view, form, field, typed) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const input = `[data-view=${view}] [name=${field}]`;
  const question = "[data-confirm-close][data-confirm-unsaved]";
  const inField = () =>
    evaluate(`(() => {
      const input = document.querySelector(${json(input)});
      return !!input && input === document.activeElement && input.value === ${json(typed)};
    })()`);
  const ask = async () => {
    await mouseClick(evaluate, `[data-tab-view=${view}] [data-tab-close]`);
    await until(`the question about ${form}`, () => exists(question));
  };

  await mouseClick(evaluate, input);
  await evaluate.devtools.send("Input.insertText", { text: typed });
  await until(`${json(typed)} typed into ${field}`, inField);
  await ask();
  const asked = await evaluate(`(() => {
    const card = document.querySelector(${json(question)});
    return {
      title: card.querySelector("h2").textContent.trim(),
      text: card.querySelector("p").textContent.trim(),
      close: card.querySelector("[data-confirm=close]").textContent.trim(),
    };
  })()`);
  if (
    asked.title !== `Close ${form}?` ||
    !asked.text.includes("What you typed in it is not saved.") ||
    asked.close !== "Close tab"
  )
    fail(`closing a tab with an unsaved form asks ${json(asked)}`);
  await until("Cancel focused", () =>
    evaluate(
      `document.activeElement === document.querySelector(${json(`${question} [data-confirm=cancel]`)})`,
    ),
  );
  await mouseClick(evaluate, `${question} [data-confirm=cancel]`);
  await until("the question gone", async () => !(await exists(question)));
  await until("the keyboard back in the kept text", inField);
  await ask();
  await mouseClick(evaluate, `${question} [data-confirm=close]`);
  await until(
    `the ${view} tab closed`,
    async () =>
      !(await exists(`[data-view=${view}]`)) &&
      !(await exists(`[data-tab-view=${view}]`)),
  );
}

/** The Logins side view (profiles, secrets, the vault's state). */
export const CREDENTIALS = "[data-credentials]";

/** Shows the Logins side view with its lists (no form open). */
export async function openProfiles(evaluate) {
  await showSideView(evaluate, "credentials");
  await until("the credentials lists", () =>
    evaluate(`!!document.querySelector("${CREDENTIALS}[data-mode=list]")`),
  );
}

/** Opens the new-profile form of the Logins side view. */
export async function newProfile(evaluate) {
  await openProfiles(evaluate);
  await mouseClick(evaluate, `${CREDENTIALS} [data-profile-new]`);
  await until("the profile form", () =>
    evaluate(`!!document.querySelector("${CREDENTIALS} [name=profile-name]")`),
  );
}

/** How long the app's pages have been stuck so far, in ms: how long their
 * calls stayed unanswered, of each that took over 5 s. A page stuck now and
 * then is a slow runner; one that stays stuck, or often is, is a fault
 * (#255): waits make up for this much of it in the whole run, and no more. */
export let pagesStuck = 0;

export const STUCK_ALLOWED_MS = 180_000;

/** Until when that is counted: calls stuck at once count once. */
export let stuckUntil = 0;

export async function until(description, probe, timeout = TIMEOUT_MS) {
  const started = Date.now();
  const made = () => Math.min(pagesStuck, STUCK_ALLOWED_MS);
  const madeBefore = made();
  // The time the page was stuck does not count: nothing can come up in it.
  const allowed = () => timeout + made() - madeBefore;
  let last;
  while (Date.now() - started < allowed()) {
    try {
      last = await probe();
      if (last) return last;
    } catch (error) {
      last = error;
    }
    await sleep(100);
  }
  fail(`timed out waiting for ${description} (last: ${String(last)})`);
}

/**
 * Fails unless a mouse at the centre of `selector` would reach it: nothing
 * drawn over it takes the click (the terminal's WebGL layers once covered
 * the questions drawn over a terminal). Resolves to that centre.
 */
export async function reachable(evaluate, selector) {
  return reachableElement(
    evaluate,
    `document.querySelector(${JSON.stringify(selector)})`,
    selector,
  );
}

/**
 * `reachable` for the element the page expression `element` gives (one
 * found by its text, say); `what` names it in a failure.
 */
export async function reachableElement(evaluate, element, what) {
  const hit = await hitOf(evaluate, element);
  if (!hit) fail(`${what} is not on screen`);
  if (!hit.reached) fail(`a click on ${what} would land on ${hit.top}`);
  return hit;
}

/** Where a mouse at the centre of `element` would land (null: no such
 * element). */
export function hitOf(evaluate, element) {
  return evaluate(`(() => {
    const element = (${element});
    if (!element) return null;
    element.scrollIntoView({ block: "nearest" });
    // The part a user sees: the box cut by every ancestor that clips
    // (a tab half out of its scrolled strip is clicked on its visible half).
    const box = element.getBoundingClientRect();
    let [left, top_, right, bottom] = [box.left, box.top, box.right, box.bottom];
    for (let around = element.parentElement; around; around = around.parentElement) {
      if (getComputedStyle(around).overflow === "visible") continue;
      const clip = around.getBoundingClientRect();
      left = Math.max(left, clip.left);
      top_ = Math.max(top_, clip.top);
      right = Math.min(right, clip.right);
      bottom = Math.min(bottom, clip.bottom);
    }
    left = Math.max(left, 0);
    top_ = Math.max(top_, 0);
    right = Math.min(right, window.innerWidth);
    bottom = Math.min(bottom, window.innerHeight);
    const seen = right > left && bottom > top_;
    const x = seen ? (left + right) / 2 : box.x + box.width / 2;
    const y = seen ? (top_ + bottom) / 2 : box.y + box.height / 2;
    const top = document.elementFromPoint(x, y);
    return {
      x,
      y,
      reached: !!top && (top === element || element.contains(top)),
      // What is there, by the control (or element) holding that point.
      top: top
        ? (top.closest("button, a, input, [role], [data-tab]") ?? top).cloneNode(false).outerHTML.slice(0, 160)
        : null,
    };
  })()`);
}

/**
 * Presses and releases a mouse button at `point` with real input events
 * over DevTools (`evaluate` from `evaluateIn` knows its page). `double`
 * sends a second click that the page sees as a double-click; `button`
 * "right" opens a context menu. `mayClose`: the click may close the page
 * (a window's Close), so a send it no longer answers is not a failure
 * (whether the control was reachable is checked before). `modifiers`: the
 * keys held, as DevTools counts them (`CTRL` 2, `SHIFT` 8).
 */
export async function mouseAt(
  evaluate,
  { x, y },
  { button = "left", double = false, mayClose = false, modifiers = 0 } = {},
) {
  const send = (type, clickCount) =>
    evaluate.devtools.send("Input.dispatchMouseEvent", {
      type,
      x,
      y,
      button: type === "mouseMoved" ? "none" : button,
      clickCount,
      modifiers,
    });
  try {
    await send("mouseMoved", 0);
    for (const clickCount of double ? [1, 2] : [1]) {
      await send("mousePressed", clickCount);
      await send("mouseReleased", clickCount);
    }
  } catch (error) {
    if (!mayClose) throw error;
  }
}

/**
 * Clicks `selector` with the mouse, as a user does (#94): fails unless it
 * is the top element at its centre, so a control something is drawn over
 * fails the test. `options` as `mouseAt`.
 */
export async function mouseClick(evaluate, selector, options) {
  await mouseClickElement(
    evaluate,
    `document.querySelector(${JSON.stringify(selector)})`,
    selector,
    options,
  );
}

/** `mouseClick` on the element the page expression `element` gives. */
export async function mouseClickElement(evaluate, element, what, options) {
  // The mouse gets there first, as a user's does: controls shown on hover
  // (a snippet's Edit) appear.
  const over = await hitOf(evaluate, element);
  if (over) {
    await evaluate.devtools.send("Input.dispatchMouseEvent", {
      type: "mouseMoved",
      x: over.x,
      y: over.y,
      button: "none",
    });
  }
  await mouseAt(evaluate, await settled(evaluate, element, what), options);
}

/**
 * The reachable centre of `element` once it stays put: a list that is
 * still filling in (the palette's hits, say) can move the element between
 * the look and the click, as it would under a user's mouse.
 */
export async function settled(evaluate, element, what) {
  // A question card takes no answer for a moment after it appears (#350):
  // wait it out, as a user's click after reading it does.
  const held = `!!(${element})?.closest("[data-card-held]")`;
  for (let tries = 0; await evaluate(held); tries++) {
    if (tries === 100) fail(`${what} stayed on a held card`);
    await sleep(40);
  }
  let last = await reachableElement(evaluate, element, what);
  for (let tries = 0; tries < 20; tries++) {
    await sleep(40);
    const now = await reachableElement(evaluate, element, what);
    if (now.x === last.x && now.y === last.y) return now;
    last = now;
  }
  fail(`${what} kept moving`);
}

/** The page expression for the visible button labelled `label` (within
 * `scope`, a selector). */
export const buttonLabelled = (label, scope = "") =>
  `[...document.querySelectorAll(${JSON.stringify(`${scope} button`.trim())})].find((b) => b.textContent.trim() === ${JSON.stringify(label)} && b.checkVisibility())`;

/** Clicks with the mouse the visible button labelled `label`. */
export const clickButton = (evaluate, label, scope = "") =>
  mouseClickElement(
    evaluate,
    buttonLabelled(label, scope),
    `the button ${label}`,
  );

/** Opens the tree's folder row `selector` with the mouse unless it is
 * open. */
export async function expandFolder(evaluate, selector) {
  const open = await evaluate(
    `document.querySelector(${JSON.stringify(selector)}).getAttribute("aria-expanded") === "true"`,
  );
  if (!open) await mouseClick(evaluate, selector);
}

/** Takes the workspace whose folder is gone off the welcome view's list. */
export async function forgetGoneWorkspace(evaluate) {
  const row = `[data-welcome-workspace=${JSON.stringify(goneWorkspace)}]`;
  await mouseClickElement(
    evaluate,
    `document.querySelector(${JSON.stringify(row)}).closest("li").querySelector("[data-welcome-forget]")`,
    "the gone workspace's Forget",
  );
  await until("the gone workspace off the list", () =>
    evaluate(`!document.querySelector(${JSON.stringify(row)})`),
  );
}

/** Each pane tool's button in a tab bar (and the new-tab button), by its
 * `data-session-action` in the "…" menu that holds them when they are
 * folded (#100). */
export const PANE_TOOLS = {
  "new-tab": "[data-new-tab]",
  "split-right": "[data-split=right]",
  "split-down": "[data-split=down]",
  "close-pane": "[data-close-pane]",
};

/**
 * Uses the pane tool `tool` of the tab bar the page expression `bar`
 * gives, with the mouse: its button, or, when the bar has folded its tools
 * (a narrow top-right pane, #100), the "…" button and the entry of its
 * menu, where "join-pane" (#705) always is. `what` names the pane in a
 * failure. Resolves to whether the tools were folded.
 */
export async function paneTool(evaluate, bar, tool, what) {
  const folded = await evaluate(
    `!!(${bar}).querySelector("[data-pane-tools-more]")`,
  );
  if (!folded && PANE_TOOLS[tool]) {
    await mouseClickElement(
      evaluate,
      `(${bar}).querySelector(${JSON.stringify(PANE_TOOLS[tool])})`,
      `${what}: ${tool}`,
    );
    return false;
  }
  await mouseClickElement(
    evaluate,
    `(${bar}).querySelector("[data-pane-menu]")`,
    `${what}: pane actions`,
  );
  const entry = `[data-session-actions] [data-session-action=${tool}]`;
  await until(`${what}: ${tool} in the pane actions`, () =>
    evaluate(`!!document.querySelector(${JSON.stringify(entry)})`),
  );
  await mouseClick(evaluate, entry);
  return folded;
}

/**
 * The entries of the "…" menu of the tab bar the page expression `bar`
 * gives (#100), opened with the mouse and closed with Escape; null when
 * the bar's tools are not folded. Fails unless the window's buttons and
 * the bar's shown tab can still be clicked.
 */
export async function foldedToolEntries(evaluate, bar, what) {
  const more = `(${bar}).querySelector("[data-pane-tools-more]")`;
  if (!(await evaluate(`!!${more}`))) return null;
  await reachable(evaluate, "[data-window-control=close]");
  await reachableElement(
    evaluate,
    `(${bar}).querySelector("[data-tab][aria-selected=true]")`,
    `${what}: the shown tab`,
  );
  await mouseClickElement(evaluate, more, `${what}: pane actions`);
  const entries = await until(`${what}: the pane actions`, () =>
    evaluate(`(() => {
      const ids = [...document.querySelectorAll("[data-session-actions] [data-session-action]")].map((entry) => entry.dataset.sessionAction);
      return ids.length > 0 && ids;
    })()`),
  );
  for (const type of ["keyDown", "keyUp"]) {
    await evaluate.devtools.send("Input.dispatchKeyEvent", {
      type,
      key: "Escape",
      code: "Escape",
      windowsVirtualKeyCode: 27,
    });
  }
  await until(
    `${what}: the pane actions closed`,
    async () =>
      !(await evaluate(`!!document.querySelector("[data-session-actions]")`)),
  );
  return entries;
}

/**
 * Hosts written outside the app are new to this computer: their stored
 * logins wait for a yes (#343), given here in the bottom card, every
 * profile's group in turn (a group's yes is offered once its list is
 * open), before the steps use them.
 */
export async function sendWaitingLogins(evaluate, what) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const card = "[data-logins-waiting]";
  const accept = "[data-logins-waiting-accept]";
  // The card follows the reload that read the files: a moment.
  const deadline = Date.now() + 10_000;
  while (!(await exists(card))) {
    if (Date.now() > deadline) return;
    await sleep(100);
  }
  for (let round = 0; await exists(card); round += 1) {
    if (round === 10) fail(`${what}' logins were never sent`);
    // Each yes folds the card back to one line: unfold it.
    if (!(await exists(accept))) {
      await clickOn("[data-logins-waiting-action=review]");
    }
    await until(`${what}' logins listed`, () => exists(accept));
    await clickOn("[data-logins-waiting-profile] summary");
    await until(`${what}' first list open`, () =>
      evaluate(`!document.querySelector(${json(accept)}).disabled`),
    );
    await clickOn(accept);
    await until(`${what}' logins sent`, async () => !(await exists(accept)));
  }
}

/**
 * Approves the known new hosts of one profile, through the bottom notice.
 * The tree can show a new folder before all its files have been read, and
 * the notice refreshes asynchronously after a reload or a yes. In a test
 * that knows exactly what it added, wait for that state rather than for
 * any notice, and finish when the shell can actually use those logins.
 */
export async function sendWaitingProfile(evaluate, profile, hosts) {
  const json = (value) => JSON.stringify(value);
  const card = "[data-logins-waiting]";
  const review = `${card} [data-logins-waiting-action=review]`;
  const group = `${card} [data-logins-waiting-profile=${json(profile)}]`;
  const accept = `${group} [data-logins-waiting-accept]`;
  const expected = [...hosts].sort();
  const same = (ids) => json([...ids].sort()) === json(expected);
  const listed = () =>
    evaluate(
      `[...document.querySelectorAll(${json(group + " [data-logins-waiting-change]")})].map((host) => host.dataset.loginsWaitingChange)`,
    );
  await until(
    `all the new ${profile} logins waiting and the notice refreshed`,
    async () => {
      const waiting = await invokeShell(evaluate, "logins_waiting");
      const ofProfile = waiting.filter((change) => change.profile === profile);
      if (!same(ofProfile.map((change) => change.host))) return false;
      return evaluate(`(() => {
      const card = document.querySelector(${json(card)});
      const review = document.querySelector(${json(review)});
      return !!review && review.getAttribute("aria-expanded") === "false" &&
        parseInt(card.querySelector(".title")?.textContent ?? "", 10) === ${waiting.length};
    })()`);
    },
  );

  await mouseClick(evaluate, review);
  await until(`the exact ${profile} list`, async () => same(await listed()));
  await mouseClick(evaluate, `${group} summary`);
  await until(
    `the exact opened ${profile} list ready to send`,
    async () =>
      same(await listed()) &&
      evaluate(`document.querySelector(${json(accept)})?.disabled === false`),
  );
  await mouseClick(evaluate, accept);

  // The notice may fold while another refresh is in flight. Don't try to
  // review it again: the intended approval is done only when every new
  // host can use the stored profile, not when a button has disappeared.
  const workspace = await openRoot(evaluate);
  await until(`all the new ${profile} logins approved`, async () => {
    for (const id of expected) {
      const login = await invokeShell(evaluate, "host_login", {
        workspace,
        id,
        protocol: null,
      });
      if (login?.kind !== "profile" || login.profile !== profile) return false;
    }
    return true;
  });
  // It must catch up with the new state, rather than hiding a stuck notice.
  // Other profiles may still be waiting (or their notice was dismissed).
  await until(`the notice refreshed after sending ${profile}`, async () => {
    const waiting = await invokeShell(evaluate, "logins_waiting");
    return evaluate(`(() => {
      const card = document.querySelector(${json(card)});
      if (!card) return true;
      const review = document.querySelector(${json(review)});
      return !!review && review.getAttribute("aria-expanded") === "false" &&
        parseInt(card.querySelector(".title")?.textContent ?? "", 10) === ${waiting.length};
    })()`);
  });
}

/** Clicks `selector` with the mouse if it is on the page. */
export async function mouseClickIfThere(evaluate, selector) {
  if (await evaluate(`!!document.querySelector(${JSON.stringify(selector)})`))
    await mouseClick(evaluate, selector);
}

/** The ids of the open session menu's entries (header or tab, #67). */
export const menuEntries = (evaluate) =>
  evaluate(
    `[...document.querySelectorAll("[data-session-actions] [data-session-action]")].map((b) => b.dataset.sessionAction)`,
  );

/**
 * Runs one of a session's actions (`data-session-action`: duplicate,
 * disconnect, reconnect, new-connection, multi-send, end-group,
 * send-break, details) from the menu on its header line (#67). The menu
 * is opened again until the action is offered (a state that just changed
 * may not have reached the menu yet: the entry was missing now and then
 * right after a connect); throws if it still is not after `within` ms.
 */
export async function sessionAction(
  evaluate,
  action,
  session = SHOWN_SESSION,
  within = 5000,
) {
  const menu = `${session} [data-session-menu]`;
  const deadline = Date.now() + within;
  for (;;) {
    await mouseClick(evaluate, menu);
    await until("the session's menu", () =>
      evaluate(`!!document.querySelector("[data-session-actions]")`),
    );
    const entry = `[data-session-actions] [data-session-action=${action}]`;
    // The menu is hidden until it is placed inside the window.
    await until("the session's menu placed", () =>
      evaluate(
        `getComputedStyle(document.querySelector("[data-session-actions]")).visibility === "visible"`,
      ),
    );
    const offered = await evaluate(`(() => {
      const entry = document.querySelector(${JSON.stringify(entry)});
      return !!entry && entry.getAttribute("aria-disabled") !== "true";
    })()`);
    if (offered) {
      try {
        await mouseClick(evaluate, entry);
        break;
      } catch (error) {
        // The menu closes by itself when the window loses focus for a
        // moment (a blur closes it): gone between the look and the click,
        // it is opened again, as a user would. Anything else is a failure.
        if (
          (await evaluate(
            `!!document.querySelector("[data-session-actions]")`,
          )) ||
          Date.now() >= deadline
        )
          throw error;
        await sleep(250);
        continue;
      }
    }
    await mouseClick(evaluate, menu);
    await until("the session's menu closed", async () =>
      evaluate(`!document.querySelector("[data-session-actions]")`),
    );
    if (Date.now() >= deadline) {
      throw new Error(`the session offers no ${action} now`);
    }
    await sleep(250);
  }
  await until("the session's menu closed", async () =>
    evaluate(`!document.querySelector("[data-session-actions]")`),
  );
}

/**
 * Fails unless the session's header is still one line of its own height,
 * whatever markers it shows (`expected`: selectors that must be in it).
 */
export async function checkHeaderLine(evaluate, session, expected = []) {
  const line = await evaluate(`(() => {
    const header = document.querySelector(${JSON.stringify(`${session} .session header`)});
    const box = header.getBoundingClientRect();
    const outside = [...header.children].filter((child) => {
      const each = child.getBoundingClientRect();
      return each.width > 0 && (each.top < box.top - 0.5 || each.bottom > box.bottom + 0.5);
    }).length;
    const missing = ${JSON.stringify(expected)}.filter((selector) => !header.querySelector(selector));
    return { height: box.height, outside, missing };
  })()`);
  if (line.height !== 30 || line.outside > 0 || line.missing.length > 0) {
    fail(`the session header is not one line: ${JSON.stringify(line)}`);
  }
}

export function startServer() {
  // One built beforehand (SMOKE_TEST_SERVER) runs as it is.
  let program = process.env.SMOKE_TEST_SERVER;
  if (!program) {
    const build = spawnSync(
      "cargo",
      ["build", "-p", "enodix-core", "--example", "test_ssh_server"],
      { stdio: "inherit" },
    );
    if (build.status !== 0) fail("could not build the test SSH server");
    program = "target/debug/examples/test_ssh_server.exe";
  }
  const server = spawn(
    program,
    [
      String(SSH_PORT),
      "--agent",
      AGENT_PIPE,
      "--old-device",
      String(OLD_DEVICE_PORT),
      "--telnet",
      String(TELNET_PORT),
      "--telnet-tls",
      String(TELNET_TLS_PORT),
      "--telnet-tls-ca",
      String(TELNET_TLS_CA_PORT),
      labCaFile,
      "--device",
      String(DEVICE_PORT),
      "--sftp",
      sftpFolder,
      // Reports 16 MiB free of 64 MiB over SFTP (statvfs, #167).
      "--sftp-space",
      String(16 * 1024 * 1024),
      String(64 * 1024 * 1024),
      "--scp-only",
      String(SCP_PORT),
      scpFolder,
      "--banner",
      String(BANNER_PORT),
      "--unsupported-device",
      String(UNSUPPORTED_PORT),
      "--small-group-device",
      String(SMALL_GROUP_PORT),
      "--encrypted-key",
      encryptedKey,
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  children.push(server);
  return new Promise((resolve, reject) => {
    server.stdout.once("data", resolve);
    server.once("exit", () => reject(new Error("the test SSH server exited")));
  });
}

/**
 * WebView2 (runtime 150 and later) ignores WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
 * in an elevated process, and in Windows Sandbox every process is elevated
 * (no UAC): there the arguments go in the machine's WebView2 policy for
 * enodix.exe instead (SMOKE_WEBVIEW2_POLICY, set by the sandbox run only;
 * it needs administrator rights, which only the sandbox's account has).
 */
export function webviewPolicy(browserArguments) {
  const done = spawnSync(
    "reg",
    [
      "add",
      String.raw`HKLM\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments`,
      "/v",
      "enodix.exe",
      "/d",
      browserArguments,
      "/f",
    ],
    { encoding: "utf8", windowsHide: true },
  );
  if (done.status !== 0)
    fail(`the WebView2 policy could not be set: ${done.stderr}`);
}

/**
 * A stand-in for 1Password's command line client (#177): Node itself under
 * the name `op.exe`, which runs `op.cjs` before anything else (through
 * NODE_OPTIONS; the script does nothing in any other Node program). It
 * keeps the arguments of each run in `op.calls`, waits while `op.locked` is
 * there (as the real one waits for the user) and prints what `op.secret`
 * holds. Never a real client: the smoke test must not touch the user's.
 */
export function secretManagerStandIn() {
  const folder = join(userData, "secret-manager");
  const file = (name) => join(folder, name);
  const standIn = {
    program: file("op.exe"),
    calls: () =>
      existsSync(file("op.calls"))
        ? readFileSync(file("op.calls"), "utf8")
            .trim()
            .split("\n")
            .map((line) => JSON.parse(line))
        : [],
    lock: () => writeFileSync(file("op.locked"), ""),
    unlock: () => rmSync(file("op.locked"), { force: true }),
    nodeOptions: `--require "${file("op.cjs").replaceAll("\\", "/")}"`,
  };
  if (existsSync(folder)) return standIn;
  mkdirSync(folder, { recursive: true });
  writeFileSync(file("op.secret"), PASSWORD);
  writeFileSync(
    file("op.cjs"),
    `const { appendFileSync, existsSync, readFileSync } = require("node:fs");
const { basename, join } = require("node:path");
if (basename(process.execPath).toLowerCase() === "op.exe") {
  const file = (name) => join(__dirname, name);
  const args = process.argv.slice(1);
  appendFileSync(file("op.calls"), JSON.stringify(args) + "\\n");
  const pause = new Int32Array(new SharedArrayBuffer(4));
  while (existsSync(file("op.locked"))) Atomics.wait(pause, 0, 0, 50);
  process.stdout.write(readFileSync(file("op.secret"), "utf8"));
  process.reallyExit(0);
}
`,
  );
  try {
    linkSync(process.execPath, standIn.program);
  } catch {
    // Another drive, or a file system without hard links.
    copyFileSync(process.execPath, standIn.program);
  }
  return standIn;
}

/** Starts the app; `env` adds to (or overrides) its usual environment. */
export function startApp(env = {}) {
  // WebView2 logs its requests and the names it looks up. Every copy
  // writes the same file (WebView2 refuses other arguments for a data
  // folder whose browser is still ending), so the last copy's log is read
  // before the next starts and truncates it.
  // SMOKE_NET_LOGS=<folder> keeps the last copy's log there.
  netLogs.file ||= join(
    process.env.SMOKE_NET_LOGS ?? userData,
    "webview-net-log.json",
  );
  mkdirSync(dirname(netLogs.file), { recursive: true });
  harvestNetLog();
  netLogs.copies += 1;
  const browserArguments = `--remote-debugging-port=${DEVTOOLS_PORT} ${netLogArguments(netLogs.file)}`;
  if (process.env.SMOKE_WEBVIEW2_POLICY) webviewPolicy(browserArguments);
  // --smoke: only a test run honours the credential store, web links and
  // policy variables below, and its windows say so in a banner (#98).
  const app = spawn(join(APP_FOLDER, "enodix.exe"), ["--smoke"], {
    stdio: "inherit",
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: browserArguments,
      WEBVIEW2_USER_DATA_FOLDER: userData,
      ENODIX_DATA_DIR: appData,
      // Credential profiles stay in memory: the smoke test never touches
      // the keychain.
      ENODIX_CREDENTIAL_STORE: "memory",
      // Web links are recorded, not opened in the browser.
      ENODIX_WEB_LINKS_TO: openedLinks,
      // It can only add rules: a policy of the computer's own goes first.
      ENODIX_POLICY_FILE: policyFile,
      // Agent profiles use the test server's agent.
      SSH_AUTH_SOCK: AGENT_PIPE,
      // The update check asks the smoke's own release server.
      ENODIX_UPDATE_ENDPOINT: releaseServer.url,
      // The stand-in for 1Password's client (#177). The app of a test run
      // never looks for the real ones on the PATH.
      NODE_OPTIONS: secretManagerStandIn().nodeOptions,
      ...env,
    },
  });
  children.push(app);
  apps.push(app);
  return app;
}

/** Keeps what the network log of the copies so far shows. */
export function harvestNetLog() {
  if (netLogs.copies === 0) return;
  for (const problem of netLogProblems(netLogs.file)) {
    const found = `copy ${netLogs.copies}: ${problem}`;
    if (!netLogs.found.includes(found)) netLogs.found.push(found);
  }
}

/** Fails if the app connected anywhere it was not sent since the last
 * check, naming too what WebView2's network logs show so far (the names
 * behind the addresses). */
export function checkConnections() {
  nothingAskedOfThePagePorts();
  try {
    connections.check();
  } catch (error) {
    harvestNetLog();
    const logged = netLogs.found.map((problem) => `  ${problem}`);
    if (logged.length > 0) {
      error.message += ["", "WebView2's network logs so far:", ...logged].join(
        String.fromCharCode(10),
      );
    }
    throw error;
  }
}

/**
 * The end of the whole-run watch (#115): every copy of the app is ended,
 * then its connections seen over the run and its WebView2's network logs
 * must show nothing but this computer.
 */
export async function noConnectionOfItsOwn(step) {
  // A copy killed earlier has a signal, not an exit code.
  const running = apps.filter(
    (app) => app.exitCode === null && app.signalCode === null,
  );
  await Promise.all(
    running.map((app) => {
      const exited = new Promise((resolve) => app.once("exit", resolve));
      app.kill();
      return exited;
    }),
  );
  // The last samples, and WebView2's last log lines.
  await sleep(2000);
  checkConnections();
  harvestNetLog();
  const logged = netLogs.found.map((problem) => `  ${problem}`);
  if (logged.length > 0) {
    fail(
      ["WebView2 reached beyond this computer:", ...logged].join(
        String.fromCharCode(10),
      ),
    );
  }
  const { processes, connections: seen, udp, probes } = connections.summary();
  const names = Object.entries(processes)
    .map(([name, count]) => `${name} ×${count}`)
    .join(", ");
  const total = Object.values(seen).reduce((sum, count) => sum + count, 0);
  if (process.env.SMOKE_PAGE_PORT_REPORT) {
    console.log(
      `PAGE PORT REPORT: port ${CLEAR_PORT}: ${pagePorts.clear.connections} connections, ${pagePorts.clear.bytes} bytes; port ${TLS_PORT}: ${pagePorts.tls.connections} connections, ${pagePorts.tls.handshakes} completed TLS handshakes, ${pagePorts.tls.requests.length} requests`,
    );
    for (const request of [
      ...pagePorts.clear.requests,
      ...pagePorts.tls.requests,
    ])
      console.log(`  ${request}`);
  }
  const listened = (port, state, got) =>
    state.listening.length > 0
      ? `port ${port}: ${state.connections} connections, ${got}`
      : `port ${port} was not the test's to listen on (${state.refused})`;
  const pagePort = [
    listened(CLEAR_PORT, pagePorts.clear, "no byte"),
    listened(
      TLS_PORT,
      pagePorts.tls,
      "none trusting the test's certificate, no request",
    ),
  ].join("; ");
  step(
    `over the whole run the app's processes (${names}) made ${total} connections, all to the test or to each other on this computer (where the test listened in place of another program: ${pagePort}), ${udp} UDP sockets (${probes} of them WebView2's IPv6 check, which sends nothing), and WebView2 (the network logs of ${netLogs.copies} copies) looked up, requested and sent nothing beyond it`,
  );
}

/**
 * The ports of this computer WebView2 takes the app's own addresses for
 * (#142). The app's pages are at `https://tauri.localhost/` and its commands
 * go to `https://ipc.localhost/`; WebView2 answers both itself. But for each
 * new page it opens a connection ahead of time (a preconnect), and a command
 * in flight when its window closes or reloads is let through to the network
 * once the window is gone. Over `http://`, as the app was built until 0.4.1,
 * such a command reached port 80 in clear: `POST /session_dock`, with its
 * arguments, to whoever listened there. So the test listens in place of
 * another program, on both loopback addresses:
 *
 * - on port 80, where nothing may arrive at all now;
 * - on port 443, as a web server with a certificate of its own making for
 *   those names: WebView2 must not trust it, so no TLS handshake may
 *   complete and no request may arrive.
 */
export const CLEAR_PORT = 80;

export const TLS_PORT = 443;

export const pagePorts = {
  clear: {
    listening: [],
    refused: "",
    connections: 0,
    bytes: 0,
    first: "",
    requests: [],
  },
  tls: {
    listening: [],
    refused: "",
    connections: 0,
    handshakes: 0,
    requests: [],
  },
  /** The step running, for what arrives during it. */
  at: "at the start",
};

/** Starts `server` on `port` of both loopback addresses' worth of `make`d
 * servers; a port that is taken or refused is said in the run's last step. */
export async function listenOnLoopback(port, state, make) {
  for (const address of ["127.0.0.1", "::1"]) {
    await new Promise((resolve) => {
      const server = make();
      server.once("error", (error) => {
        state.refused ||= `${address}: ${error.code ?? error.message}`;
        resolve();
      });
      server.listen(port, address, () => {
        server.unref();
        state.listening.push(address);
        resolve();
      });
    });
  }
}

/** Listens where WebView2 could send the app's pages and commands
 * ([`pagePorts`]). */
export async function listenOnThePagePorts() {
  const { clear, tls } = pagePorts;
  await listenOnLoopback(CLEAR_PORT, clear, () =>
    createTcpServer((socket) => {
      clear.connections += 1;
      socket.on("data", (chunk) => {
        clear.bytes += chunk.length;
        const text = chunk.toString("latin1");
        clear.first ||= text.slice(0, 120);
        // Each request's first line and host, never its body.
        for (const [, line] of text.matchAll(
          /^((?:GET|POST|PUT|HEAD|OPTIONS|DELETE) \S+) HTTP\//gm,
        )) {
          const host = /^Host: (\S+)/im.exec(text)?.[1] ?? "?";
          clear.requests.push(`${line} (${host}), ${pagePorts.at}`);
        }
        // SMOKE_PAGE_PORT_REPORT: list what came instead of failing, and
        // hang up as a closed port would, so the app goes on as usual.
        if (process.env.SMOKE_PAGE_PORT_REPORT) socket.destroy();
      });
      socket.on("error", () => {});
    }),
  );
  const fixtures = join("scripts", "fixtures");
  await listenOnLoopback(TLS_PORT, tls, () => {
    const server = createTlsServer(
      {
        key: readFileSync(join(fixtures, "page-port-key.pem")),
        cert: readFileSync(join(fixtures, "page-port-cert.pem")),
      },
      (request, response) => {
        tls.requests.push(
          `${request.method} ${request.url} (${request.headers.host ?? "?"}) over TLS, ${pagePorts.at}`,
        );
        // Answered as a server that knows nothing of it.
        response.writeHead(404).end();
      },
    );
    server.on("connection", () => (tls.connections += 1));
    server.on("secureConnection", () => (tls.handshakes += 1));
    server.on("tlsClientError", () => {});
    return server;
  });
}

/** Fails if WebView2 sent anything of the app's to this computer's ports
 * 80 or 443 (#142). */
export function nothingAskedOfThePagePorts() {
  if (process.env.SMOKE_PAGE_PORT_REPORT) return;
  const { clear, tls } = pagePorts;
  if (clear.bytes > 0) {
    fail(
      `WebView2 sent ${clear.bytes} bytes in clear to port ${CLEAR_PORT} of this computer, where another program could listen: ${JSON.stringify(clear.requests)}; they start ${JSON.stringify(clear.first)}`,
    );
  }
  if (tls.handshakes > 0 || tls.requests.length > 0) {
    fail(
      `WebView2 trusted a certificate of the test's making on port ${TLS_PORT} of this computer (${tls.handshakes} TLS handshakes completed) and asked it: ${JSON.stringify(tls.requests)}`,
    );
  }
}

/** The app's pages (one per window) DevTools lists. */
export async function pageTargets() {
  const response = await fetch(`http://127.0.0.1:${DEVTOOLS_PORT}/json/list`);
  return (await response.json()).filter((target) => target.type === "page");
}

/**
 * When a step fails (#73): a picture of every window the app has open and a
 * text file of what each page shows (its label, the open dialogs and menus,
 * and what is drawn at the middle of the window), kept in `folder`. Without
 * them a failure on a CI runner cannot be told from a slow one. Never throws:
 * a window already gone is noted and the others are still taken.
 */
export async function captureFailure(folder) {
  const notes = [];
  let targets = [];
  try {
    targets = await Promise.race([pageTargets(), sleep(10_000).then(() => [])]);
  } catch (error) {
    notes.push(`the app's pages could not be listed: ${error.message}`);
  }
  if (targets.length === 0) notes.push("no page was open to photograph");
  mkdirSync(folder, { recursive: true });
  for (const [index, target] of targets.entries()) {
    let devtools;
    try {
      devtools = await connectTarget(target);
      const evaluate = evaluateIn(devtools);
      const seen = await evaluate(`(() => {
        const label = window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null;
        const shorten = (element) => (element.textContent ?? "").replace(/\\s+/g, " ").trim().slice(0, 300);
        const open = [...document.querySelectorAll(
          "dialog[open], [role=dialog], [role=alertdialog], [role=menu], [aria-modal=true], [data-dialog], [data-menu]",
        )].map((element) => ({
          tag: element.tagName.toLowerCase(),
          role: element.getAttribute("role"),
          data: [...element.attributes].filter((a) => a.name.startsWith("data-")).map((a) => a.name + "=" + a.value),
          text: shorten(element),
        }));
        const middle = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
        const tabs = [...document.querySelectorAll("[role=tab]")].map((tab) => ({
          id: tab.dataset.tab,
          name: tab.querySelector("[data-tab-name]")?.textContent?.trim() ?? shorten(tab),
          state: tab.dataset.tabState ?? null,
          selected: tab.getAttribute("aria-selected"),
        }));
        const statuses = [...document.querySelectorAll("[role=status], [role=alert]")].map(
          (element) => ({ role: element.getAttribute("role"), text: shorten(element) }),
        );
        return {
          tabs,
          statuses,
          label,
          title: document.title,
          size: [innerWidth, innerHeight],
          open,
          atMiddle: middle && { tag: middle.tagName.toLowerCase(), data: [...middle.attributes].filter((a) => a.name.startsWith("data-")).map((a) => a.name + "=" + a.value), text: shorten(middle) },
          focused: document.activeElement && document.activeElement.tagName.toLowerCase(),
          visibility: document.visibilityState,
        };
      })()`);
      // Whether the page's timers ran on time (#394): the question cards
      // are held by one. Null when a 100 ms timer had not fired in 5 s.
      const timer = await Promise.race([
        devtools.send("Runtime.evaluate", {
          expression: `new Promise((resolve) => {
            const at = performance.now();
            setTimeout(() => resolve(Math.round(performance.now() - at)), 100);
          })`,
          awaitPromise: true,
          returnByValue: true,
        }),
        sleep(5_000).then(() => null),
      ]);
      seen.timer100msFiredAfter = timer?.result?.value ?? null;
      const name = `failed-${index}-${seen.label ?? "window"}`.replace(
        /[^A-Za-z0-9_-]/g,
        "_",
      );
      notes.push(`${name}: ${JSON.stringify(seen, null, 2)}`);
      const { data } = await devtools.send("Page.captureScreenshot");
      writeFileSync(join(folder, `${name}.png`), Buffer.from(data, "base64"));
    } catch (error) {
      notes.push(`page ${index} (${target.url}): ${error.message}`);
    } finally {
      devtools?.close();
    }
  }
  writeFileSync(join(folder, "failed.txt"), notes.join("\n\n") + "\n");
  console.error(`what the windows showed at the failure: ${folder}`);
}

/** A minimal DevTools protocol client for the app's page. */
export async function connectDevTools(timeout = TIMEOUT_MS) {
  const page = await until(
    "the app's webview",
    async () => (await pageTargets()).at(0),
    timeout,
  );
  return connectTarget(page);
}

/**
 * Connects to the window labelled `label` (#77: a detached run window is
 * `run-<id>`, a page of its own); resolves to its client and `evaluate`.
 */
export async function connectWindow(label) {
  return until(`the window ${label}`, async () => {
    for (const target of await pageTargets()) {
      const devtools = await connectTarget(target);
      const evaluate = evaluateIn(devtools);
      const shown = await evaluate(
        "window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null",
      );
      if (shown === label) return { devtools, evaluate };
      devtools.close();
    }
    return null;
  });
}

/** Whether a window labelled `label` is open (its page listed). */
export async function windowOpen(label) {
  for (const target of await pageTargets()) {
    const devtools = await connectTarget(target);
    const shown = await evaluateIn(devtools)(
      "window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null",
    ).catch(() => null);
    devtools.close();
    if (shown === label) return true;
  }
  return false;
}

/** A DevTools protocol client for one page target. */
export async function connectTarget(page) {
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
  // A page that goes away (a window closed by the call itself) never
  // answers: its calls fail instead of waiting forever, which hung the
  // run now and then (#79). A call unanswered for a minute fails too.
  let closed = false;
  socket.addEventListener("close", () => {
    closed = true;
    for (const [id, waiter] of pending) {
      pending.delete(id);
      waiter.reject(new Error(`the page went away during ${waiter.method}`));
    }
  });
  // Says and counts a call the page was slow to answer; not one that waits
  // for something in the page.
  const answered = (method, params, after) => {
    if (after < 5_000 || params.awaitPromise) return;
    const now = Date.now();
    pagesStuck += now - Math.max(now - after, stuckUntil);
    stuckUntil = now;
    console.log(
      `note: the page did not answer ${method} for ${(after / 1000).toFixed(1)} s`,
    );
  };
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      if (closed) {
        reject(new Error(`the page is gone (${method})`));
        return;
      }
      const id = ++nextId;
      const timer = setTimeout(() => {
        if (pending.delete(id)) {
          answered(method, params, 60_000);
          reject(new Error(`no answer to ${method} within 60 s`));
        }
      }, 60_000);
      const sent = Date.now();
      const settle = (how) => (value) => {
        clearTimeout(timer);
        answered(method, params, Date.now() - sent);
        how(value);
      };
      pending.set(id, {
        method,
        resolve: settle(resolve),
        reject: settle(reject),
      });
      socket.send(JSON.stringify({ id, method, params }));
    });
  return { send, close: () => socket.close() };
}

/** The answer to the window command `command` about the page's own
 * window (`evaluate` does not wait for promises: the answer is kept on the
 * page and read back). */
export async function windowCommand(evaluate, command) {
  const key = `__smokeWindow_${command}`;
  await evaluate(`(() => {
    window.${key} = null;
    const internals = window.__TAURI_INTERNALS__;
    internals
      .invoke("plugin:window|${command}", { label: internals.metadata.currentWindow.label })
      .then((value) => (window.${key} = { value }));
  })()`);
  const answer = await until(`the window's answer to ${command}`, () =>
    evaluate(`window.${key}`),
  );
  return answer.value;
}

/**
 * The window's buttons (#80), in the order shown: their marker, accessible
 * name, tooltip, and whether they sit in a bar marked as the window's top
 * bar, flush with the window's top right corner.
 */
export function windowButtons(evaluate) {
  return evaluate(`[...document.querySelectorAll("[data-window-control]")]
    .filter((button) => button.checkVisibility())
    .map((button) => {
      const box = button.getBoundingClientRect();
      return {
        control: button.dataset.windowControl,
        name: button.getAttribute("aria-label"),
        title: button.title,
        inBar: !!button.closest("[data-window-bar]"),
        top: Math.round(box.top),
        right: Math.round(window.innerWidth - box.right),
      };
    })`);
}

/** Checks the window has no system frame and its own three buttons, at
 * its top right corner, named and with tooltips (#80). */
export async function checkOwnFrame(
  evaluate,
  where,
  maximizeName = "Maximize",
) {
  const json = (value) => JSON.stringify(value);
  if ((await windowCommand(evaluate, "is_decorated")) !== false)
    fail(`${where} has the system's title bar`);
  const buttons = await windowButtons(evaluate);
  const expected = [
    ["minimize", "Minimize"],
    ["maximize", maximizeName],
    ["close", "Close"],
  ];
  const ok =
    buttons.length === 3 &&
    expected.every(
      ([control, name], at) =>
        buttons[at].control === control &&
        buttons[at].name === name &&
        buttons[at].title === name &&
        buttons[at].inBar &&
        buttons[at].top === 0,
    ) &&
    buttons[2].right === 0;
  if (!ok) fail(`${where}'s window buttons are ${json(buttons)}`);
}

/**
 * The window `evaluate` reaches at its narrowest (#120: below about 560 px
 * with the side view open, the window's buttons left the window): its
 * least width `least`, the window's minimum (DevTools sets any width, the
 * minimum not kept: asked for 200 px, the page was 200 px wide; a user
 * cannot make it narrower than `least`). Its three buttons are then
 * whole inside the window at its top right, each the top element at its
 * centre and at its corners, after everything else of their bar (nothing
 * of the bar runs under them); the bar keeps an empty part that drags the
 * window; Maximize maximizes there and Restore brings the narrow window
 * back. Then the window's width as it was. Minimize is checked reachable,
 * not clicked (a minimized window is hard to bring back from here, #80).
 * Resolves to what was measured, for the step's words.
 */
export async function narrowFrame(evaluate, where, least) {
  const json = (value) => JSON.stringify(value);
  const devtools = evaluate.devtools;
  const { windowId, bounds } = await devtools.send(
    "Browser.getWindowForTarget",
  );
  await devtools.send("Browser.setWindowBounds", {
    windowId,
    bounds: { width: least, height: bounds.height },
  });
  const width = await until(`${where} at its narrowest`, async () => {
    const now = await evaluate("window.innerWidth");
    return now >= least - 1 && now <= least + 1 && now;
  });
  // The bar folds its tools once it has measured itself.
  await still(evaluate, "[data-window-bar]", `the bar of ${where}`);
  const measure = () =>
    evaluate(`(() => {
      const controls = document.querySelector("[data-window-controls]");
      const bar = controls?.closest("[data-window-bar]");
      if (!bar) return { missing: true };
      const box = controls.getBoundingClientRect();
      const buttons = [...controls.querySelectorAll("[data-window-control]")].map((button) => {
        const own = button.getBoundingClientRect();
        // The centre and points 3 px in from each corner.
        const points = [
          [own.left + own.width / 2, own.top + own.height / 2],
          [own.left + 3, own.top + 3],
          [own.right - 3, own.top + 3],
          [own.left + 3, own.bottom - 3],
          [own.right - 3, own.bottom - 3],
        ];
        const covered = points
          .map(([x, y]) => document.elementFromPoint(x, y))
          .filter((top) => !top || !(top === button || button.contains(top)))
          .map((top) => top ? top.cloneNode(false).outerHTML.slice(0, 120) : "nothing");
        return {
          control: button.dataset.windowControl,
          left: Math.round(own.left),
          right: Math.round(own.right),
          top: Math.round(own.top),
          width: Math.round(own.width),
          covered,
        };
      });
      // Everything else of the bar ends before the buttons begin.
      const under = [...bar.children]
        .filter((child) => child !== controls && child.checkVisibility())
        .filter((child) => child.getBoundingClientRect().width > 0)
        .filter((child) => child.getBoundingClientRect().right > box.left + 0.5)
        .map((child) => child.cloneNode(false).outerHTML.slice(0, 120));
      // An empty part of the bar that drags the window: its spacer (a
      // pane's bar) or its title (a run or config window).
      const empty = bar.querySelector(".spacer, [data-window-title]");
      const room = empty?.getBoundingClientRect();
      const at = room && document.elementFromPoint(room.left + room.width / 2, room.top + room.height / 2);
      const drags = !!at?.closest("[data-tauri-drag-region]") &&
        !at.closest("button, input, select, textarea, a, [role=tab]");
      return {
        width: window.innerWidth,
        buttons,
        under,
        drag: { width: Math.round(room?.width ?? 0), drags },
        barRight: Math.round(bar.getBoundingClientRect().right),
      };
    })()`);
  const found = await measure();
  const names = found.buttons?.map((button) => button.control) ?? [];
  const inside = found.buttons?.every(
    (button) =>
      button.left >= 0 &&
      button.right <= found.width &&
      button.top === 0 &&
      button.width >= 40 &&
      button.covered.length === 0,
  );
  if (
    found.missing ||
    json(names) !== json(["minimize", "maximize", "close"]) ||
    !inside ||
    found.buttons[2].right !== found.width ||
    found.under.length > 0 ||
    found.drag.width < 16 ||
    !found.drag.drags
  )
    fail(`${where} at ${width} px: ${json(found)}`);
  await reachable(evaluate, "[data-window-control=minimize]");
  const maximized = () => windowCommand(evaluate, "is_maximized");
  await mouseClick(evaluate, "[data-window-control=maximize]");
  await until(`${where} maximized by its button at ${width} px`, maximized);
  await until(`${where}'s button offering Restore`, () =>
    evaluate(
      `document.querySelector("[data-window-control=maximize]").getAttribute("aria-label") === "Restore"`,
    ),
  );
  await mouseClick(evaluate, "[data-window-control=maximize]");
  // Restored to the size Windows kept for it, which is not the one
  // DevTools set (the first run waited for the narrow width in vain).
  await until(
    `${where} restored by its button`,
    async () => !(await maximized()),
  );
  await devtools.send("Browser.setWindowBounds", {
    windowId,
    bounds: { width: bounds.width, height: bounds.height },
  });
  await until(
    `${where} as wide as before`,
    async () =>
      Math.abs((await evaluate("window.innerWidth")) - bounds.width) <= 1,
  );
  return width;
}

/**
 * A folder of other things and nothing of a workspace, as a Documents
 * folder chosen by mistake (#131): made once, the same for every part.
 */
export function otherThingsFolder() {
  const folder = join(userData, "documents");
  if (!existsSync(folder)) {
    mkdirSync(join(folder, "Photos"), { recursive: true });
    writeFileSync(join(folder, "letter.txt"), "Dear ...\n");
    writeFileSync(
      join(folder, "docker-compose.yml"),
      "services:\n  web:\n    image: nginx\n",
    );
    writeFileSync(join(folder, "Photos", "beach.jpg"), "jpeg");
  }
  return folder;
}

/** Every entry below `folder` (hidden ones too), by path, with its text. */
export function entriesBelow(folder, found = {}) {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) {
      found[`${path}/`] = "";
      entriesBelow(path, found);
    } else found[path] = readFileSync(path, "utf8");
  }
  return found;
}

/**
 * The question before a folder of other things becomes a workspace (#131):
 * what was found, what opening does, the folder's path, Cancel focused.
 */
export async function checkOpenFolderQuestion(evaluate, text, folder) {
  const said = await text("[data-confirm-open-folder]");
  for (const words of [
    "Make this folder a workspace?",
    "No host files here",
    "_workspace.yaml",
    folder,
  ]) {
    if (!said.includes(words))
      fail(`the question does not say ${words}: ${said}`);
  }
  const focused = await evaluate(
    "document.activeElement?.dataset.confirmFolder ?? null",
  );
  if (focused !== "cancel") fail(`the question focuses ${focused}, not Cancel`);
}

/** Every file of the folder below `root`, by path, with its text. */
export function filesBelow(root, folder = root, found = {}) {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) filesBelow(root, path, found);
    else
      found[path.slice(root.length + 1).replaceAll("\\", "/")] = readFileSync(
        path,
        "utf8",
      );
  }
  return found;
}

/**
 * What the areas use to act on the main window of the copy `app`, through
 * its page `devtools`: read the page, type, click, answer the host-key
 * question, and say that a step passed.
 */
export function pageTools(app, devtools) {
  const evaluate = evaluateIn(devtools);
  const text = (selector) =>
    evaluate(
      `document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`,
    );
  // The session the keyboard goes to (the active pane's); others run in
  // other tabs and panes.
  const screen = () => screenOf(evaluate, SHOWN_SESSION);
  const status = () => text(`${SHOWN_SESSION} [role=status]`);
  // Clicks the button on screen with this label (other tabs have theirs).
  const click = (label) => clickButton(evaluate, label);
  const type = (keys) => typeKeys(devtools, keys);
  // Fills fields of the first form matching `form` that has every one of
  // them, then submits it. Not just the first form: a tab kept open from
  // an earlier step (the host or snippet editor) has a form of its own.
  const fillForm = (fields, form = "form") =>
    evaluate(`(() => {
      const fields = ${JSON.stringify(fields)};
      const form = [...document.querySelectorAll(${JSON.stringify(form)})].find(
        (candidate) =>
          Object.keys(fields).every((name) =>
            candidate.querySelector("[name=" + name + "]"),
          ),
      );
      if (!form) throw new Error("no form with " + Object.keys(fields).join(", "));
      for (const [name, value] of Object.entries(fields)) {
        const input = form.querySelector("[name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
      form.requestSubmit();
    })()`);
  // Changes a field of the selected host in the host editor tab (the
  // details sheet only summarises it) and saves it to the host's file.
  const changeField = (selector, value) =>
    editHost(evaluate, [[selector, value]]);
  // Types into a side-panel field of a folder and commits it, as leaving
  // the field does (a folder is edited in the sheet, and saved at once).
  const changeFolderField = async (selector, value) => {
    await showDetails(evaluate);
    // The panel's fields are drawn a moment after it shows (#139: slower in
    // Windows Sandbox).
    await until(`the side panel's ${selector}`, () =>
      evaluate(
        `!!document.querySelector(".side " + ${JSON.stringify(selector)})`,
      ),
    );
    await evaluate(`(() => {
      const input = document.querySelector(".side " + ${JSON.stringify(selector)});
      input.value = ${JSON.stringify(value)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  };
  const quickConnect = async (password) => {
    await until("the quick-connect form", () =>
      evaluate(`!!document.querySelector("input[name=host]")`),
    );
    await fillForm({
      host: "127.0.0.1",
      port: String(SSH_PORT),
      username: USERNAME,
      password,
    });
  };
  // Scrolled into view first: a long tree can hide the element.
  const centreOf = (selector) =>
    evaluate(`(() => {
      const element = document.querySelector(${JSON.stringify(selector)});
      element.scrollIntoView({ block: "nearest" });
      const box = element.getBoundingClientRect();
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    })()`);
  const mouse = (type, { x, y }, extra = {}) =>
    devtools.send("Input.dispatchMouseEvent", { type, x, y, ...extra });
  // A real double-click, through the mouse, in the middle of the element.
  // On a host: a tab or the connect view comes for it a moment later. Until
  // then the session shown is still the one before, and a connected one would
  // pass for the host's own.
  const doubleClick = async (selector) => {
    const selected = () =>
      evaluate(
        `[...document.querySelectorAll("[role=tab][aria-selected=true]")].map((tab) => tab.dataset.tab).join()`,
      );
    const before = (await status()) === "Connected" && (await selected());
    await mouseClick(evaluate, selector, { double: true });
    if (before === false) return;
    await until(
      `${selector} opened, or an error saying why not`,
      async () =>
        (await selected()) !== before ||
        (await evaluate(`!!document.querySelector(".edit-error")`)),
    );
  };
  // Waits for the host-key question of the given kind ("first-use" or
  // "changed") and returns its text and fingerprints. The card comes once
  // the app has the device's key: after the TCP connect, the SSH
  // identification and the key exchange, each of which the app gives its
  // connect timeout (DEFAULT_CONNECT_TIMEOUT, 15 s). A wait of 15 s in all
  // failed connects the app still counted in time (#394: two CI runs where
  // the card came about 15 s after the click, its hold not yet over), so
  // the wait outlasts the three; a slow one is noted, and a timeout says
  // whether the card was missing, held, or waiting for its session.
  const hostKeyCheck = async (kind) => {
    const started = Date.now();
    const found = await until(
      `the ${kind} host-key question`,
      async () => {
        const seen = await evaluate(`(() => {
          const card = document.querySelector("[data-host-key=${kind}]");
          const tab = document.querySelector("[role=tab][aria-selected=true]");
          if (!card) return { missing: true, tab: tab?.dataset.tabState ?? null };
          const shown = (which) =>
            card.querySelector("[data-fingerprint=" + which + "]")?.textContent;
          return {
            held: card.hasAttribute("data-card-held"),
            ready: !card.querySelector("button:disabled"),
            text: card.textContent,
            presented: shown("presented"),
            stored: shown("stored"),
          };
        })()`);
        if (seen.ready) return seen;
        throw new Error(
          seen.missing
            ? `no card yet, the selected tab ${seen.tab}`
            : seen.held
              ? "the card is shown, held"
              : "the card is shown, its buttons off (no session yet)",
        );
      },
      // Three of the app's connect timeouts, and a little for the card.
      3 * 15_000 + 5_000,
    );
    const took = Date.now() - started;
    if (took > 5_000) {
      console.log(
        `note: the ${kind} host-key question took ${(took / 1000).toFixed(1)} s`,
      );
    }
    return found;
  };
  // With the mouse: a button something is drawn over fails here.
  const decideHostKey = (decision) =>
    mouseClick(evaluate, `[data-decision=${decision}]`);
  // A step passes only if the app connected nowhere else meanwhile.
  const step = (message) => {
    checkConnections();
    console.log(`ok - ${message}`);
    connections.during(`the step after "${message}"`);
    pagePorts.at = `after "${message.slice(0, 70)}"`;
  };
  // Set SMOKE_SCREENSHOTS to a folder to keep pictures of the window.
  // Every screen photographed is also checked for contrast, in both
  // themes (#79), whether or not pictures are kept.
  const screenshot = async (name) => {
    await checkContrast(evaluate, name);
    const folder = process.env.SMOKE_SCREENSHOTS;
    if (!folder) return;
    mkdirSync(folder, { recursive: true });
    const { data } = await devtools.send("Page.captureScreenshot");
    writeFileSync(join(folder, `${name}.png`), Buffer.from(data, "base64"));
  };
  return {
    app,
    devtools,
    evaluate,
    text,
    screen,
    status,
    click,
    type,
    fillForm,
    changeField,
    changeFolderField,
    quickConnect,
    centreOf,
    mouse,
    doubleClick,
    hostKeyCheck,
    decideHostKey,
    step,
    screenshot,
  };
}

/** The app launches and shows its name. */
export async function appShown({ evaluate, text, screenshot, step }) {
  // The app launches and shows its name. The first page takes a while on a
  // runner that has just started (#255).
  const name = await until(
    "the window title",
    () => evaluate("document.title"),
    60_000,
  );
  const heading = await until("the app name on screen", () => text("h1"));
  if (heading !== name) fail(`heading ${heading} differs from title ${name}`);
  // The screen and window the run sees (a CI runner's is small), for reading a
  // failure that depends on size.
  console.log(
    "window:",
    JSON.stringify(
      await evaluate(`({ inner: [innerWidth, innerHeight], outer: [outerWidth, outerHeight],
        screen: [screen.width, screen.height], available: [screen.availWidth, screen.availHeight],
        ratio: devicePixelRatio })`),
    ),
  );
  await screenshot("quick-connect");
  step(`app launched, named "${name}"`);
}

/** Runs `expression` in the page `devtools` is connected to. */
export function evaluateIn(devtools) {
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await devtools.send(
      "Runtime.evaluate",
      { expression, returnByValue: true },
    );
    if (exceptionDetails) {
      const detail = exceptionDetails.exception?.description ?? "";
      fail(`page error: ${exceptionDetails.text} ${detail}`);
    }
    return result.value;
  };
  // Its page's client, for the mouse (`mouseClick`).
  evaluate.devtools = devtools;
  return evaluate;
}

/** What the shell's command `command` answers to `args`, through the page
 * of `evaluate` (`evaluateIn`): awaited, as `evaluate` itself does not. */
export async function invokeShell(evaluate, command, args = {}) {
  const { result, exceptionDetails } = await evaluate.devtools.send(
    "Runtime.evaluate",
    {
      expression: `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args)})`,
      awaitPromise: true,
      returnByValue: true,
    },
  );
  if (exceptionDetails) {
    const detail = exceptionDetails.exception?.description ?? "";
    fail(`${command} failed: ${exceptionDetails.text} ${detail}`);
  }
  return result.value;
}

/** The open workspace's folder as the shell has it: what a command that
 * names something of a workspace says it was made for (#518). */
export async function openRoot(evaluate) {
  return (await invokeShell(evaluate, "workspace_current")).root;
}

/**
 * WebView2's own processes gone after the app that started them: they end a
 * moment later, and a copy started before that would get the old ones. Its
 * DevTools port answers no more, and the browser has let go of the lock it
 * keeps on its data folder (the file goes with the process).
 */
export async function browserEnded() {
  const lock = join(userData, "EBWebView", "lockfile");
  await until(
    "the browser of the app that ended gone too",
    async () => {
      if (existsSync(lock)) return false;
      const answers = await fetch(
        `http://127.0.0.1:${DEVTOOLS_PORT}/json/version`,
      ).then(
        () => true,
        () => false,
      );
      return !answers;
    },
    30_000,
  );
}

/**
 * What `selector` matches, and all in it, in the same place at four looks in
 * a row, 50 ms apart: a layout that measures itself has done so.
 */
export async function still(evaluate, selector, what) {
  const places = () =>
    evaluate(`(() => {
      const all = [...document.querySelectorAll(${JSON.stringify(selector)})];
      return JSON.stringify(all.flatMap((each) => [each, ...each.querySelectorAll("*")]).map((each) => {
        const { x, y, width, height } = each.getBoundingClientRect();
        return [x, y, width, height];
      }));
    })()`);
  let last = await places();
  let same = 0;
  await until(`${what} still`, async () => {
    const now = await places();
    same = now === last ? same + 1 : 0;
    last = now;
    return same >= 3;
  });
}

/** Reloads the page of `window` ({ devtools, evaluate }): resolves once the
 * page asked is the new one, not the one before the reload. */
export async function reloadPage(window) {
  await window.evaluate("void (window.smokeBeforeReload = true)");
  await window.devtools.send("Page.reload");
  await until("the page loaded again", () =>
    window.evaluate(
      `!window.smokeBeforeReload && document.readyState === "complete"`,
    ),
  );
}

/** Ends `app` and starts it again (with `env` added to its environment);
 * resolves to the new one and its page. */
export async function restartApp(app, devtools, env = {}) {
  devtools.close();
  app.kill();
  await new Promise((resolve) =>
    app.exitCode === null ? app.once("exit", resolve) : resolve(),
  );
  await browserEnded();
  const next = startApp(env);
  const page = await connectDevTools();
  return { app: next, devtools: page, evaluate: evaluateIn(page) };
}

/** Opens the run-script dialog on the folder `folder`, which folds or unfolds
 * its row. */
export async function openScriptJob(evaluate, folder = "Jobs") {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const folderRow = `nav button[data-item=folder][data-path="${folder}"]`;
  await until(`the ${folder} folder in the tree`, () => exists(folderRow));
  await mouseClick(evaluate, folderRow);
  await showDetails(evaluate);
  await folderAction(evaluate, "run-script");
  await until("the run-script tab", () =>
    exists(`${JOB_TAB}[data-step=script]`),
  );
}

/** The labels of the open session windows. */
export async function sessionWindowLabels() {
  const labels = [];
  for (const target of await pageTargets()) {
    const client = await connectTarget(target);
    const label = await evaluateIn(client)(
      "window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null",
    ).catch(() => null);
    client.close();
    if (label?.startsWith("session-")) labels.push(label);
  }
  return labels;
}

/** The tabs a window shows: id, state and name. */
export function tabsIn(evaluate) {
  return evaluate(`[...document.querySelectorAll("[data-tab-bar] [role=tab]")].map((tab) => ({
    id: Number(tab.dataset.tab),
    state: tab.dataset.tabState,
    name: tab.querySelector("[data-tab-name]")?.textContent ?? "",
  }))`);
}

/** Presses `key` (with `modifiers`) through `client`. */
export async function pressIn(
  client,
  key,
  code,
  windowsVirtualKeyCode,
  modifiers,
) {
  await sendKey(client, { key, code, windowsVirtualKeyCode, modifiers });
}

/** Presses and lets go of the key `event` tells of (its `key`, `code`…),
 * through `client`. */
export async function sendKey(client, event) {
  await client.send("Input.dispatchKeyEvent", { type: "keyDown", ...event });
  await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
}

/** Types `text` through `client`, a key at a time; `\r` is Enter. */
export async function typeKeys(client, text) {
  for (const char of text) {
    const key =
      char === "\r"
        ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
        : { key: char };
    await client.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      text: char,
      ...key,
    });
    await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
  }
}

/**
 * Moves the connected session `name` of the main window to a new session
 * window, and resolves to that window (`label`, `devtools`, `evaluate`)
 * once it shows the session connected.
 */
export async function moveToNewWindow(evaluate, name) {
  const tab = (await tabsIn(evaluate)).find(
    (each) => each.name === name && each.state === "connected",
  );
  if (!tab)
    fail(
      `no connected ${name} to move: ${JSON.stringify(await tabsIn(evaluate))}`,
    );
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${tab.id}"]`);
  await until(`${name} shown`, () =>
    evaluate(
      `!!document.querySelector('.slot[data-tab="${tab.id}"][data-active]')`,
    ),
  );
  const before = new Set(await sessionWindowLabels());
  await sessionAction(evaluate, "open-in-window", SHOWN_SESSION);
  const label = await until("the new session window", async () =>
    (await sessionWindowLabels()).find((each) => !before.has(each)),
  );
  const window = await connectWindow(label);
  await until(`${name} connected in its window`, async () => {
    const tabs = await tabsIn(window.evaluate);
    if (tabs.some((each) => each.name === name && each.state === "connected"))
      return true;
    // What the window shows instead, for the time-out's message.
    throw new Error(JSON.stringify(tabs));
  });
  return { label, ...window };
}

/**
 * Searches the palette open in `evaluate`'s window for `query` until
 * `selector` is listed (the workspace may still be reloading a file just
 * written), then chooses it.
 */
export async function paletteChoose(evaluate, query, selector) {
  const set = (value) =>
    evaluate(`(() => {
      const input = document.querySelector("input[name=palette-query]");
      input.value = ${JSON.stringify(value)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  await until(`${selector} in the palette`, async () => {
    if (await evaluate(`!!document.querySelector(${JSON.stringify(selector)})`))
      return true;
    await set("");
    await set(query);
    await sleep(200);
    return evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  });
  // Clicked: another hit may rank first, and Enter takes that one.
  await mouseClick(evaluate, selector);
}

/** Closes the window `evaluate` reaches with its own Close button. */
export function closeWithButton(evaluate) {
  return mouseClick(evaluate, `[data-window-control=close]`, {
    mayClose: true,
  });
}

/** The keys held during a click, as DevTools counts them. */
export const CTRL = 2;

export const SHIFT = 8;

/** Reads the system clipboard's text (independently of the app). */
export function readClipboard() {
  const result = spawnSync(
    "powershell",
    ["-NoProfile", "-Command", "[Console]::Out.Write((Get-Clipboard -Raw))"],
    { encoding: "utf8" },
  );
  return result.stdout ?? "";
}

/** Puts `text` on the system clipboard (independently of the app). */
export function writeClipboard(text) {
  spawnSync(
    "powershell",
    ["-NoProfile", "-Command", "Set-Clipboard -Value $env:SMOKE_CLIPBOARD"],
    { env: { ...process.env, SMOKE_CLIPBOARD: text } },
  );
}

/** Whether an `ssh` client is on the PATH, which "Open with the system ssh"
 * needs (Windows Sandbox has none unless sandbox.mjs maps the host's). */
export function systemSshOnPath() {
  const finder = process.platform === "win32" ? "where.exe" : "which";
  return spawnSync(finder, ["ssh"], { stdio: "ignore" }).status === 0;
}

/** Whether the ssh client on the PATH runs at all (`ssh -V`): the one lent
 * to Windows Sandbox is there but exits at once (#265). */
export function systemSshRuns() {
  const run = spawnSync("ssh", ["-V"], { stdio: "ignore", timeout: 10_000 });
  if (run.status !== 0) {
    console.log(
      `ssh -V: exit status ${run.status}${run.error ? ` (${run.error.message})` : ""}`,
    );
  }
  return run.status === 0;
}
