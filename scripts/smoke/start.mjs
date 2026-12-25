// How a run of the end-to-end smoke test (scripts/smoke.mjs) starts: the
// servers and the app, and the states an area can ask to start from.

import { writeFileSync, rmSync, mkdirSync } from "node:fs";
import { join } from "node:path";

import {
  DEVTOOLS_PORT,
  INSTALLED_MARKER,
  PASSWORD,
  PORTABLE_MARKER,
  SSH_PORT,
  USERNAME,
  appData,
  appShown,
  connectDevTools,
  createWorkspace,
  expandFolder,
  filesBelow,
  forgetGoneWorkspace,
  headlessInventory,
  listenOnThePagePorts,
  mouseClick,
  pageTools,
  paneTool,
  startApp,
  startReleaseServer,
  startServer,
  startWatching,
  until,
  userData,
  workspace,
} from "./helpers.mjs";

/**
 * Makes the workspace, starts the servers and the app, and waits for its
 * window. `checksForUpdates`: whether the app may look for a newer release at
 * its start, whose notice would lie over what the other areas click. Resolves
 * to what the areas are given: `pageTools`, and what an area leaves there for
 * a later one.
 */
export async function startRun({ checksForUpdates }) {
  mkdirSync(userData, { recursive: true });
  createWorkspace();
  if (!checksForUpdates) {
    writeFileSync(
      join(appData, "preferences.yaml"),
      "check_for_updates: false\n",
    );
  }
  // What the workspace holds before the app opens it: opening must not
  // change a file (#61: an upgrade leaves workspace files alone).
  const workspaceBefore = filesBelow(workspace);
  headlessInventory();
  rmSync(PORTABLE_MARKER, { force: true });
  writeFileSync(INSTALLED_MARKER, "");
  await startReleaseServer();
  await startServer();
  await listenOnThePagePorts();
  await startWatching();
  const app = startApp();
  // The first copy on a fresh machine (a CI runner) takes WebView2 a while to
  // bring up: wait longer than for the later copies.
  const devtools = await connectDevTools(90000);
  // Windows updates WebView2 by itself, so the log says which one ran (#447).
  const { Browser } = await (
    await fetch(`http://127.0.0.1:${DEVTOOLS_PORT}/json/version`)
  ).json();
  console.log(`WebView2: ${Browser}`);
  const context = { ...pageTools(app, devtools), workspaceBefore };
  await appShown(context);
  return context;
}

/**
 * The states an area can start from, each on top of the one before. A run
 * brings the app to a state only if no area before has (`leaves`), so an
 * area run alone starts as it would in the whole run.
 */
const STATES = [
  { name: "launched", reach: async () => {} },
  { name: "workspace", reach: openWorkspace },
  { name: "session", reach: openSession },
  { name: "three sessions", reach: openThreeSessions },
];

/** The place of the state `name` among them. */
export function stateIndex(name) {
  const index = STATES.findIndex((state) => state.name === name);
  if (index < 0) throw new Error(`no state ${name}`);
  return index;
}

/** Brings the app from the state numbered `from` to the one named `to`;
 * resolves to the number of the state it is in. */
export async function reach(context, from, to) {
  const wanted = stateIndex(to);
  for (let index = from + 1; index <= wanted; index++) {
    await STATES[index].reach(context);
    console.log(`start - ${STATES[index].name}`);
  }
  return Math.max(from, wanted);
}

/**
 * For an area that starts from a session and does not run right after the one
 * before it in the table (those between were left out): a connected quick
 * connection shown, whatever the last area left there.
 */
export async function shownSession(context) {
  const { evaluate, screen, status } = context;
  if (
    (await status()) === "Connected" &&
    (await screen()).trimEnd().endsWith("test-ssh$")
  )
    return;
  if (!(await evaluate(`!!document.querySelector(".slot.connect")`)))
    await newTab(context);
  await quickSession(context);
  console.log("start - a session of its own");
}

/** The smoke workspace opened from the welcome view. */
async function openWorkspace({ evaluate }) {
  const row = `[data-welcome-workspace=${JSON.stringify(workspace)}]`;
  await until("the welcome view", () =>
    evaluate(`!!document.querySelector(${JSON.stringify(row)})`),
  );
  await forgetGoneWorkspace(evaluate);
  await mouseClick(evaluate, row);
  await until("the opened workspace's tree", () =>
    evaluate(
      `!document.querySelector("[data-welcome]") && !!document.querySelector("nav [data-item=folder][data-path=Lab]")`,
    ),
  );
}

/** A quick connection to the test server, its host key remembered, in a
 * window as wide as `quickConnections` leaves it; the Lab folder unfolded. */
async function openSession(context) {
  const { evaluate, devtools } = context;
  const { windowId, bounds } = await devtools.send(
    "Browser.getWindowForTarget",
  );
  await devtools.send("Browser.setWindowBounds", {
    windowId,
    bounds: { width: 800, height: bounds.height - 200 },
  });
  await devtools.send("Browser.grantPermissions", {
    permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"],
  });
  await quickSession(context, { hostKey: true });
  await until("the shell prompt", async () =>
    (await context.screen()).includes("test-ssh$"),
  );
  await expandFolder(evaluate, "nav [data-item=folder][data-path=Lab]");
}

/** Quick connections beside those open, until three are connected. */
async function openThreeSessions(context) {
  for (let count = await connectedTabs(context); count < 3; count++) {
    await newTab(context);
    await quickSession(context);
  }
}

/** A new tab in the active pane, with the connect view. */
const newTab = ({ evaluate }) =>
  paneTool(
    evaluate,
    `document.querySelector(".pane.active [data-tab-bar]")`,
    "new-tab",
    "the active pane",
  );

const connectedTabs = ({ evaluate }) =>
  evaluate(
    `document.querySelectorAll('[role=tab][data-tab-state=connected]').length`,
  );

/** Fills in the quick-connect form shown and waits for the session. */
async function quickSession(context, { hostKey = false } = {}) {
  const { evaluate, fillForm, hostKeyCheck, decideHostKey } = context;
  const before = await connectedTabs(context);
  await until("the connect view", () =>
    evaluate(`!!document.querySelector(".slot.connect input[name=host]")`),
  );
  await fillForm(
    {
      host: "127.0.0.1",
      port: String(SSH_PORT),
      username: USERNAME,
      password: PASSWORD,
    },
    ".slot.connect form:has(input[name=host])",
  );
  if (hostKey) {
    await hostKeyCheck("first-use");
    await decideHostKey("trustAndRemember");
  }
  await until(
    "the quick connection connected",
    async () => (await connectedTabs(context)) === before + 1,
  );
}
