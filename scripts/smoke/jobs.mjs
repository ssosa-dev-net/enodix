// Areas of the end-to-end smoke test (scripts/smoke.mjs). Jobs, saved jobs and schedules.

import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer as createTcpServer } from "node:net";
import { basename, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CREDENTIALS,
  DEVICE_PORT,
  HOST_EDITOR,
  JOBS_SIDE,
  JOB_TAB,
  PASSWORD,
  PREFERENCES,
  RUN_TAB,
  SHOWN_SESSION,
  SSH_PORT,
  TELNET_PORT,
  USERNAME,
  appData,
  checkContrast,
  checkHeaderLine,
  checkOwnFrame,
  chooseEntry,
  clickButton,
  closeHostEditor,
  closePreferences,
  closeTabOf,
  connectWindow,
  connections,
  editHost,
  editHostField,
  expandFolder,
  fail,
  folderAction,
  hostAction,
  invokeShell,
  mouseClick,
  mouseClickElement,
  mouseClickIfThere,
  narrowFrame,
  newProfile,
  openHostEditor,
  openPreferences,
  openRoot,
  openRun,
  pageTargets,
  paneTool,
  readClipboard,
  reloadPage,
  saveHostEdits,
  sendWaitingLogins,
  sessionAction,
  showDetails,
  showSideView,
  tmpdir,
  until,
  windowOpen,
  workspace,
  workspaceLogs,
} from "./helpers.mjs";

// The key file of a security key that does not exist (#124): its handle is
// random. Nothing here may ask a real one for a touch, so it is only planned
// with, never logged in with.
const SECURITY_KEY_FILE = resolve(
  "crates/core/tests/fixtures/keys/ed25519_sk_client",
);

/**
 * A running job's run in a window of its own (#77): its tab's "Open in
 * window" closes the tab and opens a second window (a second DevTools
 * page) showing what already happened, in the same theme and font; the
 * main window still counts the job. Reloaded, the window still shows it
 * (the shell keeps the jobs). Closed, the job goes on; detached again
 * from its reopened tab, it docks back as a tab and the window goes.
 */
async function detachedRunWindow({ evaluate, exists, clickOn, run, step }) {
  const json = (value) => JSON.stringify(value);
  const label = `run-${run}`;
  const tab = `${RUN_TAB} [data-run-details="${run}"]`;
  const inRun = `[data-detached=run][data-detached-run="${run}"]`;
  const host = (state) =>
    `${inRun} [data-run-details="${run}"] [data-run-host="Jobs/jobs-r1.yaml"][data-host-state=${state}]`;
  const showing = async (window, what) => {
    const shown = (selector) =>
      window.evaluate(`!!document.querySelector(${json(selector)})`);
    await until(`the run's window ${what}`, () => shown(host("running")));
    await until(`the output so far, in the window ${what}`, async () =>
      (
        await window.evaluate(
          `document.querySelector(${json(`${inRun} [data-run-output]`)})?.textContent ?? ""`,
        )
      ).includes("lab-r1# hang"),
    );
    // (The window reads the live jobs once it has loaded.)
    for (const selector of [
      `${inRun} [data-run-action=dock]`,
      `${inRun} [data-run-action=cancel]`,
    ]) {
      await until(`the run's window ${what} with ${selector}`, () =>
        shown(selector),
      );
    }
    for (const selector of [
      "[data-rail]",
      ".terminal",
      `${inRun} [data-run-action=detach]`,
      `${inRun} [data-run-action=again]`,
    ]) {
      if (await shown(selector)) fail(`the run's window shows ${selector}`);
    }
  };
  const look = (target) =>
    target(`({
      theme: document.documentElement.dataset.theme,
      font: getComputedStyle(document.documentElement).getPropertyValue("--font-mono").trim(),
    })`);

  await clickOn(`${tab} [data-run-action=detach]`);
  await until("the run's tab closed", async () => !(await exists(tab)));
  let window = await connectWindow(label);
  await showing(window, "opened");
  await checkContrast(window.evaluate, "run window");
  // Its own frame too (#80), with its title in the bar.
  await checkOwnFrame(window.evaluate, "the run's window");
  const titled = await until("the run's window title", () =>
    window.evaluate(`(() => {
      const bar = document.querySelector("[data-window-bar] [data-window-title]")?.textContent;
      return bar && bar === document.title && document.title.endsWith(${json(`run ${run}`)}) && bar;
    })()`),
  );
  step(`the run's window has the app's own frame, titled "${titled}"`);
  await heldToItsPage(window.evaluate, showing.bind(null, window), step);
  {
    const least = await narrowFrame(window.evaluate, "the run's window", 420);
    step(
      `at its narrowest (${least} px) the run's window's three buttons stayed whole inside it at its top right, over nothing, beside its title that drags it, and Maximize and Restore answered`,
    );
  }
  const main = await look(evaluate);
  const detached = await look(window.evaluate);
  if (json(main) !== json(detached) || !main.font.includes("Cascadia Mono"))
    fail(
      `the run's window looks ${json(detached)}, the main one ${json(main)}`,
    );
  if (!(await exists('[data-rail=jobs][data-jobs-running="1"]')))
    fail("the rail no longer counts the detached job");
  await showSideView(evaluate, "jobs");
  await until("the Jobs view listing the detached job running", () =>
    exists(`${JOBS_SIDE} [data-run="${run}"][data-run-state=running]`),
  );
  await showSideView(evaluate, "hosts");
  step(
    "a running job's run opened in a window of its own, showing what already happened, in the app's theme and font; the main window still counts it",
  );

  // A reload forgets nothing: the shell keeps the job.
  await reloadPage(window);
  await showing(window, "reloaded");
  step("the run's window, reloaded, still shows the running job");

  // Closed by its own Close button (#80): the job goes on.
  await mouseClick(window.evaluate, `[data-window-control=close]`, {
    mayClose: true,
  });
  window.devtools.close();
  await until(
    "the run's window closed",
    async () => !(await windowOpen(label)),
  );
  await sleep(500);
  if (!(await exists('[data-rail=jobs][data-jobs-running="1"]')))
    fail("closing the run's window stopped the job");
  step("closing the run's window left the job running");

  // Again from its reopened tab, then docked back.
  await openRun(evaluate, run);
  await clickOn(`${tab} [data-run-action=detach]`);
  await until("the run's tab closed again", async () => !(await exists(tab)));
  window = await connectWindow(label);
  await showing(window, "opened again");
  await mouseClick(window.evaluate, `${inRun} [data-run-action=dock]`, {
    mayClose: true,
  });
  window.devtools.close();
  await until("the run's tab in the main window", () => exists(tab));
  await until("the run's window gone", async () => !(await windowOpen(label)));
  step(
    "Dock back opened the run as a tab in the main window and closed its window",
  );
}

/**
 * What a script in the run's window could not do (#493): call a command its
 * page does not use, open a window, or take the page to another address.
 * `showing` waits until the page shows its run.
 */
async function heldToItsPage(evaluate, showing, step) {
  for (const command of ["session_open", "secret_save", "host_save"]) {
    await evaluate(`(() => {
      window.__smokeRefused = null;
      window.__TAURI_INTERNALS__
        .invoke(${JSON.stringify(command)}, {})
        .then(() => (window.__smokeRefused = "answered"), (error) => (window.__smokeRefused = String(error)));
    })()`);
    const said = await until(`the answer to ${command}`, () =>
      evaluate("window.__smokeRefused"),
    );
    if (!/not allowed/.test(said))
      fail(`the run's window may call ${command}: ${said}`);
  }
  // An address of this computer where nothing listens.
  const elsewhere = "https://127.0.0.1:1/";
  // Counted: a refused window.open still returns an object in WebView2.
  const windows = (await pageTargets()).length;
  await evaluate(`(() => {
    window.open(${JSON.stringify(elsewhere)});
    window.__smokeStays = true;
    window.location.href = ${JSON.stringify(elsewhere)};
  })()`);
  await sleep(1000);
  if ((await evaluate("window.__smokeStays")) !== true)
    fail("the run's window left the app's page");
  if ((await pageTargets()).length !== windows)
    fail("the run's window opened another window");
  await showing("held to its page");
  step(
    "the run's window was refused commands its page does not use, opened no window and stayed on the app's page",
  );
}

/**
 * After the restart (#124): the run of the job the app was closed on
 * (`quittingWithLiveSessions`) is kept as ended, its host cancelled, and
 * its tab says the app was closed while it ran.
 */
export async function jobCutByClosing({ evaluate, run, step }) {
  const json = (value) => JSON.stringify(value);
  await showSideView(evaluate, "jobs");
  const row = `${JOBS_SIDE} [data-run="${run}"]`;
  await until("the run cut by closing, listed", () =>
    evaluate(`!!document.querySelector(${json(row)})`),
  );
  const state = await evaluate(
    `document.querySelector(${json(row)}).dataset.runState`,
  );
  if (state !== "ended") fail(`the run cut by closing is ${state}`);
  await mouseClick(evaluate, row);
  const reason = await until("its reason shown", () =>
    evaluate(
      `document.querySelector(${json(`${RUN_TAB} [data-run-details="${run}"] [data-run-cancel-reason]`)})?.textContent.trim() ?? null`,
    ),
  );
  if (reason !== "Cancelled: the app was closed while the job ran.")
    fail(`the run cut by closing says: ${reason}`);
  if (
    !(await evaluate(
      `!!document.querySelector(${json(`${RUN_TAB} [data-run-host="Jobs/jobs-r1.yaml"][data-host-state=cancelled]`)})`,
    ))
  )
    fail("the run cut by closing does not show its host cancelled");
  step(
    "after the restart, the job the app was closed on is kept as cancelled because the app was closed",
  );
  // Left as the steps after it expect: no run tab, the Hosts view.
  await closeTabOf(evaluate, `${RUN_TAB} [data-run-details="${run}"]`);
  await showSideView(evaluate, "hosts");
}

/**
 * Jobs (#42): a snippet run on a folder whose platform is set there,
 * against the example server's device-mode shell. Pre-flight lists the
 * skipped hosts with their reasons and asks once for the production host;
 * an untrusted host key fails the host (a job never trusts a key); once the
 * key is trusted in a terminal, the job runs and shows the device's plain
 * output. The second run starts from the host's side panel, one host at a
 * time (#43: the frr definition turns paging off first). A third run of a
 * command that never returns is cancelled, keeping its output.
 */
export async function jobs({
  evaluate,
  mouse,
  centreOf,
  click,
  fillForm,
  doubleClick,
  status,
  screen,
  text,
  type,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const profilesDialog = CREDENTIALS;
  const folder = join(workspace, "Jobs");
  const backupHostFile = join(folder, "jobs-b1.yaml");
  const renamedHostFile = join(folder, "jobs-b2.yaml");
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;

  // A profile for the job's hosts.
  await newProfile(evaluate);
  await fillForm(
    {
      "profile-name": "jobs-login",
      "profile-username": USERNAME,
      "profile-password": PASSWORD,
    },
    `${profilesDialog} form`,
  );
  await until("the jobs profile listed", () =>
    exists(`${profilesDialog}[data-mode=list] [data-profile="jobs-login"]`),
  );
  await showSideView(evaluate, "hosts");

  // The folder sets the platform (frr: its prompt matches `lab-r1#`), the
  // profile and the device's port for its hosts.
  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    `platform: frr\ncredential_profile: jobs-login\nport: ${DEVICE_PORT}\n`,
  );
  writeFileSync(
    join(folder, "jobs-r1.yaml"),
    "address: 127.0.0.1\nenvironment: production\n",
  );
  writeFileSync(
    join(folder, "jobs-telnet.yaml"),
    "address: 127.0.0.1\nprotocol: telnet\n",
  );
  writeFileSync(
    join(folder, "jobs-odd.yaml"),
    "address: 127.0.0.1\nplatform: toaster\nlegacy_crypto: true\n",
  );
  writeFileSync(
    snippetsFile,
    `${savedSnippets ?? ""}Job check: "show hostname\\necho site {{site}}\\n"\nJob hang: hang\nJob configure: configure interface Loopback9\nJob reload: reload\nJob steps:\n  steps:\n    - echo stepped\n`,
  );
  const folderRow = 'nav button[data-item=folder][data-path="Jobs"]';
  await until("the Jobs folder in the tree", () => exists(folderRow));
  await showSideView(evaluate, "snippets");
  await until("the job snippet loaded", () =>
    exists('[data-snippet="Job check"]'),
  );
  await showSideView(evaluate, "hosts");

  // From the Jobs view (#705), on the folder chosen beside New job.
  await showSideView(evaluate, "jobs");
  await evaluate(`(() => {
    const select = document.querySelector("[name=new-job-folder]");
    select.value = "Jobs";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await chooseEntry(evaluate, "[data-new-job-menu]", "run-snippet");
  await until("the run-snippet tab from New job", () => atStep("snippet"));
  const newJobTitle = await text(`${JOB_TAB} h2`);
  if (!newJobTitle.includes("Jobs"))
    fail(`New job on the Jobs folder opened "${newJobTitle}"`);
  await closeTabOf(evaluate, JOB_TAB);
  await showSideView(evaluate, "hosts");
  step("New job in the Jobs view opened a job on the folder chosen beside it");

  const runFromFolder = async () => {
    await clickOn(folderRow);
    await showDetails(evaluate);
    await until("the Jobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the run-snippet tab", () => atStep("snippet"));
  };
  const pickSnippet = (name) =>
    evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = ${json(name)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  /** Sets how many hosts run at once. */
  const setParallel = (value) =>
    evaluate(`(() => {
      const input = document.querySelector("${dialog} [name=job-parallel]");
      input.value = ${json(String(value))};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  /** Sets the job's quiet time (the empty string clears it). */
  const setQuiet = (value) =>
    evaluate(`(() => {
      const input = document.querySelector("${dialog} [name=job-quiet-timeout]");
      input.value = ${json(String(value))};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  /**
   * Picks the snippet, answers the variable, and checks pre-flight: the
   * skipped hosts, and whether jobs-r1 is warned that its host key is not
   * trusted yet (#129).
   */
  const preflight = async (expectSkipped, expectUntrusted) => {
    await pickSnippet("Job check");
    await until("the snippet's text shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes(
        "echo site {{site}}",
      ),
    );
    // "Carry on after errors" is offered, and off unless set (#156).
    const carryOn = await evaluate(
      `document.querySelector("${dialog} [name=job-carry-on]")?.checked ?? null`,
    );
    if (carryOn !== false) fail(`carry on after errors starts as ${carryOn}`);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the variables step", () => atStep("variables"));
    const asked = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-variable]")].map((i) => i.dataset.variable).join(",")`,
    );
    if (asked !== "site") fail(`the job asked for ${asked}, not site`);
    await fillForm({ "job-variable-0": "lab-site" }, `${dialog} form`);
    await until("the pre-flight list", () => atStep("preflight"));
    const plan = await evaluate(`(() => {
      const d = document.querySelector("${dialog}");
      return {
        runs: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost),
        skipped: Object.fromEntries([...d.querySelectorAll("[data-job-skipped]")].map(
          (r) => [r.dataset.jobSkipped, r.dataset.skipReason])),
        production: d.querySelector("[data-job-production-names]")?.textContent ?? "",
        startDisabled: d.querySelector("[data-job=start]").disabled,
        keyWarning: d.querySelector('[data-job-host="Jobs/jobs-r1.yaml"] [data-job-host-key]')?.dataset.jobHostKey ?? null,
        keyMessage: d.querySelector('[data-job-host="Jobs/jobs-r1.yaml"] [data-job-host-key]')?.textContent ?? "",
        untrusted: d.querySelector("[data-job-summary] [data-job-untrusted]")?.dataset.jobUntrusted ?? null,
      };
    })()`);
    if (json(plan.runs) !== json(["Jobs/jobs-r1.yaml"])) {
      fail(`the job would run on ${json(plan.runs)}`);
    }
    if (expectUntrusted) {
      if (
        plan.keyWarning !== "device" ||
        !plan.keyMessage.includes(`127.0.0.1 port ${DEVICE_PORT}`) ||
        !plan.keyMessage.includes("not trusted yet") ||
        !plan.keyMessage.includes("connecting to it once in a terminal") ||
        plan.untrusted !== "1"
      ) {
        fail(`pre-flight did not warn of the untrusted key: ${json(plan)}`);
      }
    } else if (plan.keyWarning !== null || plan.untrusted !== null) {
      fail(`pre-flight warns of a trusted key: ${json(plan)}`);
    }
    // Pre-flight says which error rule applies to the host (#156): frr's
    // built-in error patterns.
    const rule = await evaluate(
      `document.querySelector('${dialog} [data-job-host="Jobs/jobs-r1.yaml"]')?.textContent ?? ""`,
    );
    if (!rule.includes("Stops at the first error line matching ^(% "))
      fail(`pre-flight did not say the error rule: ${json(rule)}`);
    // And its two times with where they come from (#157): the app's.
    if (
      !rule.includes(
        "Quiet time 60 s (the default), longest command 1800 s (the default)",
      )
    )
      fail(`pre-flight did not say the host's times: ${json(rule)}`);
    const times = await evaluate(`(() => {
      const d = document.querySelector("${dialog}");
      return [
        d.querySelector("[name=job-quiet-timeout]")?.placeholder ?? null,
        d.querySelector("[name=job-command-timeout]")?.placeholder ?? null,
      ];
    })()`);
    if (json(times) !== json(["60", "1800"]))
      fail(`the time inputs show ${json(times)} as their defaults`);
    // The row opens the exact lines the host will be sent, the variable
    // filled in, and every host's lines copy as text (#158).
    const linesRow = `${dialog} [data-job-lines="Jobs/jobs-r1.yaml"]`;
    await clickOn(`${dialog} [data-job-lines-toggle="Jobs/jobs-r1.yaml"]`);
    await until("the host's lines open", () => exists(linesRow));
    const sent = await evaluate(
      `[...document.querySelectorAll('${linesRow} li code')].map((c) => c.textContent)`,
    );
    if (!sent.includes("echo site lab-site") || !sent.includes("show hostname"))
      fail(`pre-flight did not show the filled lines: ${json(sent)}`);
    await clickOn(`${dialog} [data-job-copy-all] button`);
    await until(
      "all the lines on the clipboard",
      () =>
        readClipboard().includes("# jobs-r1") &&
        readClipboard().includes("echo site lab-site"),
    );
    await clickOn(`${dialog} [data-job-lines-toggle="Jobs/jobs-r1.yaml"]`);
    if (json(plan.skipped) !== json(expectSkipped)) {
      fail(`the job skips ${json(plan.skipped)}`);
    }
    if (plan.production !== "jobs-r1" || !plan.startDisabled) {
      fail(`the production host must be confirmed first: ${json(plan)}`);
    }
    const parallel = await evaluate(
      `document.querySelector("${dialog} [name=job-parallel]").value`,
    );
    if (parallel !== "10") fail(`hosts at once starts at ${parallel}, not 10`);
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until("the start button enabled", () =>
      evaluate(
        `!document.querySelector("${dialog} [data-job=start]").disabled`,
      ),
    );
  };
  const startDisabled = () =>
    evaluate(`document.querySelector("${dialog} [data-job=start]").disabled`);
  const finished = async () => {
    await until("the job finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    return evaluate(`(() => {
      const row = document.querySelector('${dialog} [data-job-result="Jobs/jobs-r1.yaml"]');
      return {
        state: row.dataset.hostState,
        reason: row.querySelector("[data-job-reason]")?.textContent ?? "",
        output: row.querySelector("[data-job-output]").textContent,
      };
    })()`);
  };

  try {
    // A telnet host that answers its login from a profile with a password
    // runs in a snippet job, and pre-flight marks it unencrypted (#134). So
    // does a serial console's host (part 2), whose row names its port and
    // the logout the job sends at the end (planned only: COM250 is a port
    // no machine has, never opened). In a folder of its own, removed after,
    // so the Jobs folder's runs stay.
    const telnetFolder = join(workspace, "TelnetJobs");
    mkdirSync(telnetFolder, { recursive: true });
    writeFileSync(
      join(telnetFolder, "jobs-answered.yaml"),
      `address: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\nanswer_login: true\nplatform: ios\ncredential_profile: jobs-login\n`,
    );
    writeFileSync(
      join(telnetFolder, "jobs-console.yaml"),
      "address: 192.0.2.52\nprotocol: serial\nserial:\n  port: COM250\nanswer_login: true\nplatform: ios\ncredential_profile: jobs-login\n",
    );
    const telnetRow = 'nav button[data-item=folder][data-path="TelnetJobs"]';
    await until("the TelnetJobs folder in the tree", () => exists(telnetRow));
    // Written outside the app, they are hosts this computer has not seen:
    // their stored login waits for a yes (#343), given in the bottom card.
    await sendWaitingLogins(evaluate, "the TelnetJobs hosts");
    await clickOn(telnetRow);
    await showDetails(evaluate);
    await until("the TelnetJobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the telnet folder's run-snippet tab", () => atStep("snippet"));
    await pickSnippet("Job hang");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the telnet job's pre-flight", () => atStep("preflight"));
    const marked = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-host]")].map((r) => [r.dataset.jobHost, r.querySelector("[data-job-unencrypted]")?.textContent ?? null, r.querySelector("[data-job-serial]")?.dataset.jobSerial ?? null, r.querySelector("[data-job-logout]")?.textContent.replace(/\\s+/g, " ") ?? null])`,
    );
    const telnetMark = marked.find(
      ([id]) => id === "TelnetJobs/jobs-answered.yaml",
    );
    const consoleMark = marked.find(
      ([id]) => id === "TelnetJobs/jobs-console.yaml",
    );
    if (
      marked.length !== 2 ||
      !telnetMark?.[1]?.includes("telnet (unencrypted)") ||
      telnetMark[2] !== null ||
      consoleMark?.[1] !== null ||
      consoleMark[2] !== "COM250" ||
      !consoleMark[3]?.includes('"exit"')
    )
      fail(`the telnet and serial job's pre-flight marks ${json(marked)}`);
    await screenshot("job-preflight-telnet");
    step(
      'a snippet job runs on a telnet host that answers its login, and pre-flight marks it "telnet (unencrypted)"; a serial console\'s row names its port and its logout (#134)',
    );
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until(
      "the telnet job tab closed",
      async () => !(await exists(dialog)),
    );
    rmSync(telnetFolder, { recursive: true, force: true });
    await until(
      "the TelnetJobs folder gone",
      async () => !(await exists(telnetRow)),
    );

    // A host whose login needs a touch of a security key is left out
    // (#124): planned only, so no security key is asked for anything.
    await newProfile(evaluate);
    await until("the profile form's ways to log in", () =>
      exists(`${profilesDialog} [name=profile-auth]`),
    );
    await evaluate(`(() => {
      const select = document.querySelector("${profilesDialog} [name=profile-auth]");
      select.value = "private_key";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until("the key file field", () =>
      exists(`${profilesDialog} [name=profile-key-file]`),
    );
    await fillForm(
      {
        "profile-name": "jobs-touch",
        "profile-username": USERNAME,
        "profile-key-file": SECURITY_KEY_FILE,
      },
      `${profilesDialog} form`,
    );
    await until("the security key's profile listed", () =>
      exists(`${profilesDialog} [data-profile="jobs-touch"]`),
    );
    await showSideView(evaluate, "hosts");
    const touchFolder = join(workspace, "TouchJobs");
    mkdirSync(touchFolder, { recursive: true });
    writeFileSync(
      join(touchFolder, "jobs-touched.yaml"),
      "address: 192.0.2.53\nplatform: ios\ncredential_profile: jobs-touch\n",
    );
    const touchRow = 'nav button[data-item=folder][data-path="TouchJobs"]';
    await until("the TouchJobs folder in the tree", () => exists(touchRow));
    await clickOn(touchRow);
    await showDetails(evaluate);
    await until("the TouchJobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the TouchJobs folder's run-snippet tab", () =>
      atStep("snippet"),
    );
    await pickSnippet("Job hang");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the security key job's pre-flight", () => atStep("preflight"));
    const touched = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-skipped]")].map((r) => [r.dataset.jobSkipped, r.dataset.skipReason, r.textContent])`,
    );
    if (
      touched.length !== 1 ||
      touched[0][0] !== "TouchJobs/jobs-touched.yaml" ||
      touched[0][1] !== "keyNeedsTouch" ||
      !touched[0][2].includes("needs a touch")
    )
      fail(`the security key job's pre-flight skips ${json(touched)}`);
    step(
      "pre-flight leaves out a host whose login needs a touch of a security key, and says so (#124)",
    );
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until(
      "the security key job tab closed",
      async () => !(await exists(dialog)),
    );
    rmSync(touchFolder, { recursive: true, force: true });
    await until(
      "the TouchJobs folder gone",
      async () => !(await exists(touchRow)),
    );

    await runFromFolder();
    await preflight(
      {
        "Jobs/jobs-odd.yaml": "noPlatform",
        // Telnet without Answer the login: a job cannot type it (#134).
        "Jobs/jobs-telnet.yaml": "noLoginAnswers",
      },
      true,
    );
    await screenshot("job-preflight");
    step(
      "pre-flight lists the host that runs, the skipped ones with their reasons, and asks for production",
    );
    step(
      "pre-flight warns that the device's host key is not trusted yet and counts it in the summary (#129)",
    );
    step(
      "the snippet step offers carry on after errors, off, and pre-flight says the host stops at its platform's error patterns (#156)",
    );
    step(
      "pre-flight shows each host's quiet time and longest command with where they come from, and the job's own inputs refuse 0 and more than a day (#157)",
    );
    step(
      "a host's row in pre-flight opens the exact lines it will be sent with the variable filled in, and Copy all as text puts every host's lines on the clipboard (#158)",
    );

    // Its host key was never trusted: the job refuses it.
    await clickOn(`${dialog} [data-job=start]`);
    const refused = await finished();
    if (refused.state !== "failed" || !refused.reason.includes("not trusted")) {
      fail(`an untrusted key did not fail the host: ${json(refused)}`);
    }
    step("a host whose key is not trusted yet fails the job, naming the key");
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));

    // Trusted once in a terminal, the key lets the job in.
    await expandFolder(evaluate, folderRow);
    const hostRow = 'nav [data-host="Jobs/jobs-r1.yaml"]';
    await until("jobs-r1 in the tree", () => exists(hostRow));
    await doubleClick(hostRow);
    await until("the device's host-key question", () =>
      exists("[data-host-key=first-use] [data-decision=trustAndRemember]"),
    );
    await clickOn("[data-decision=trustAndRemember]");
    await until("the device's prompt", async () =>
      (await screen()).includes("lab-r1#"),
    );
    await sessionAction(evaluate, "disconnect");
    await until(
      "the device session closed",
      async () => (await status()) !== "Connected",
    );

    await clickOn(hostRow);
    await showDetails(evaluate);
    await until("jobs-r1's side panel", () => exists(".side [data-host-menu]"));
    await hostAction(evaluate, "run-snippet");
    await until("the run-snippet tab for the host", () => atStep("snippet"));
    // Trusted now: no warning.
    await preflight({}, false);
    // Hosts at once: 1 to 50.
    for (const refused of ["0", "51"]) {
      await setParallel(refused);
      await until(`${refused} hosts at once refused`, startDisabled);
    }
    // The quiet time: 1 to 86400 seconds, or empty for the default (#157).
    for (const refused of ["0", "86401"]) {
      await setQuiet(refused);
      await until(`a quiet time of ${refused} refused`, startDisabled);
    }
    await setQuiet("");
    await setParallel(1);
    await until(
      "one host at once accepted",
      async () => !(await startDisabled()),
    );
    await clickOn(`${dialog} [data-job=start]`);
    const ran = await finished();
    const expected = [
      "lab-r1# terminal length 0",
      "lab-r1# show hostname",
      "lab-r1",
      "lab-r1# echo site lab-site",
      "site lab-site",
      "lab-r1#",
    ].join("\n");
    if (ran.state !== "done" || !ran.output.includes(expected)) {
      fail(`the job's result: ${json(ran)}`);
    }
    if (ran.output.includes("\u001b")) fail("the job's output has escapes");
    await screenshot("job-done");
    step(
      "the job turned paging off, logged in by itself and showed the device's plain output",
    );
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));

    // A host behind a jump host that asks for its login (#125): left out,
    // until "Log in now" has opened the connection the job then uses. Not
    // started.
    const behindFile = join(folder, "jobs-behind.yaml");
    const jobBastion = join(workspace, "Lab", "jobs-bastion.yaml");
    writeFileSync(
      jobBastion,
      `name: jobs-bastion\naddress: 127.0.0.1\nport: ${SSH_PORT}\n`,
    );
    writeFileSync(
      behindFile,
      "address: 127.0.0.1\njump_host: Lab/jobs-bastion.yaml\n",
    );
    const behindRow = 'nav [data-host="Jobs/jobs-behind.yaml"]';
    await until("jobs-behind in the tree", () => exists(behindRow));
    // Written on disk, so its stored login waits for a yes (#343).
    await sendWaitingLogins(evaluate, "jobs-behind");
    await clickOn(behindRow);
    await showDetails(evaluate);
    await hostAction(evaluate, "run-snippet");
    await until("the run-snippet tab on jobs-behind", () => atStep("snippet"));
    await pickSnippet("Job configure");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the pre-flight list", () => atStep("preflight"));
    const logInNow = `${dialog} [data-job-jump-login="Lab/jobs-bastion.yaml"]`;
    await until("Log in now offered", () => exists(logInNow));
    if (
      !(await exists(`${dialog} [data-job-skipped="Jobs/jobs-behind.yaml"]`)) ||
      !(await startDisabled())
    )
      fail("a host behind a jump host that asks was not left out");
    await screenshot("job-jump-login");
    await clickOn(logInNow);
    let jumpAnswered = false;
    await until("the way logged in to", async () => {
      if (await exists("[data-host-key] [data-decision=trustOnce]"))
        await mouseClickIfThere(evaluate, "[data-decision=trustOnce]");
      else if (!jumpAnswered && (await exists("[data-login-prompt]"))) {
        jumpAnswered = true;
        await evaluate(`(() => {
          const card = document.querySelector("[data-login-prompt]");
          [...card.querySelectorAll("input")].forEach((input, index) => {
            input.value = index === 0 ? ${json(USERNAME)} : ${json(PASSWORD)};
            input.dispatchEvent(new Event("input", { bubbles: true }));
          });
          card.requestSubmit();
        })()`);
      }
      return exists(
        `${dialog} [data-job-route="Lab/jobs-bastion.yaml"][data-route-open]`,
      );
    });
    await until("jobs-behind counted", () =>
      exists(`${dialog} [data-job-host="Jobs/jobs-behind.yaml"]`),
    );
    await screenshot("job-jump-logged-in");
    step(
      "a job's pre-flight left out a host behind a jump host that asks, logged in to it now and counted the host",
    );
    await clickOn("[data-tab-view=job] [data-tab-close]");
    await until("the job tab closed", async () => !(await exists(dialog)));
    // Closed from the status line; the rest goes on as before.
    await clickOn("[data-status-shared-jumps]");
    await until("the question before closing", () =>
      exists("[data-close-jumps=close]"),
    );
    await clickOn("[data-close-jumps=close]");
    await until(
      "no shared connection in the status line",
      async () => !(await exists("[data-status-shared-jumps]")),
    );
    rmSync(behindFile);
    rmSync(jobBastion);
    await until(
      "jobs-behind gone from the tree",
      async () => !(await exists(behindRow)),
    );
    await clickOn(hostRow);
    await showDetails(evaluate);
    await until("jobs-r1's side panel", () => exists(".side [data-host-menu]"));

    // A command that never returns: cancelled, its output kept.
    await hostAction(evaluate, "run-snippet");
    await until("the run-snippet tab again", () => atStep("snippet"));

    // The command guard (#120): pre-flight names the line that can take
    // the device down, and Start waits for its own yes besides the
    // production host's. Not started: Back to the snippet.
    await pickSnippet("Job reload");
    await until("the reload snippet shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes("reload"),
    );
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the reload pre-flight", () => atStep("preflight"));
    const guardedJob = await until("the guarded line in pre-flight", () =>
      evaluate(
        `document.querySelector("${dialog} [data-job-guarded] [data-guarded-line] code")?.textContent ?? null`,
      ),
    );
    if (guardedJob !== "reload")
      fail(`pre-flight named ${json(guardedJob)} as the guarded line`);
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await sleep(300);
    if (!(await startDisabled()))
      fail("a job that sends reload could start without its own yes");
    await clickOn(`${dialog} [name=job-confirm-guarded]`);
    await until(
      "the start button enabled",
      async () => !(await startDisabled()),
    );
    step(
      "a job's pre-flight named its reload line and Start waited for its yes",
    );
    await clickButton(evaluate, "Back", dialog);
    await until("the run-snippet tab again", () => atStep("snippet"));
    // A snippet with steps (#162): the tab shows its steps and says how
    // each host runs them, and pre-flight lists each step for the host.
    // Not started: Back to the snippet.
    await pickSnippet("Job steps");
    await until("the steps snippet shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes(
        "echo stepped",
      ),
    );
    if (!(await exists(`${dialog} [data-job-steps-note]`)))
      fail("the job tab did not say how each host runs a snippet's steps");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the steps pre-flight", () => atStep("preflight"));
    const stepsToggle = `${dialog} [data-job-lines-toggle="Jobs/jobs-r1.yaml"]`;
    const stepsOpen = await evaluate(
      `document.querySelector('${stepsToggle}')?.getAttribute("aria-expanded") ?? null`,
    );
    if (stepsOpen !== "true") await clickOn(stepsToggle);
    await until("the host's steps listed", async () =>
      (await text(`${dialog} [data-job-lines="Jobs/jobs-r1.yaml"]`)).includes(
        "1. Send \u201cecho stepped\u201d",
      ),
    );
    step(
      "a job's tab showed a snippet's steps and pre-flight listed each step",
    );
    await clickButton(evaluate, "Back", dialog);
    await until("the run-snippet tab again", () => atStep("snippet"));
    await pickSnippet("Job hang");
    await until("the hang snippet shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes("hang"),
    );
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the pre-flight list", () => atStep("preflight"));
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until(
      "the start button enabled",
      async () => !(await startDisabled()),
    );
    await clickOn(`${dialog} [data-job=start]`);
    const hostOutput = `${dialog} [data-job-output="Jobs/jobs-r1.yaml"]`;
    await until("the hang command sent", async () =>
      (await text(hostOutput)).includes("lab-r1# hang"),
    );
    // Its tab closed, the job goes on: a notice says so, the rail counts it.
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    await until("the notice that the job goes on", () =>
      exists("[data-job-still-running]"),
    );
    await until("the rail shows one job running", () =>
      exists('[data-rail=jobs][data-jobs-running="1"]'),
    );
    await screenshot("job-running-indicator");
    step(
      "closing a running job's tab leaves it running, says so, and the rail counts it",
    );
    await clickOn("[data-job-notice=dismiss]");

    // The Jobs side view: every run, the running one at the top.
    await showSideView(evaluate, "jobs");
    await until("the runs listed", () => exists(`${JOBS_SIDE} [data-runs]`));
    const listed = () =>
      evaluate(`[...document.querySelectorAll("${JOBS_SIDE} [data-run]")].map((r) => ({
        id: r.dataset.run,
        state: r.dataset.runState,
        title: r.querySelector(".title").textContent,
      }))`);
    await until("three runs listed", async () => (await listed()).length === 3);
    const runs = await listed();
    if (
      json(runs.map((r) => [r.title, r.state])) !==
      json([
        ["Job hang", "running"],
        ["Job check", "ended"],
        ["Job check", "ended"],
      ])
    ) {
      fail(`the runs listed: ${json(runs)}`);
    }
    // Today's activity (#153) lists the same runs, each with its operator.
    // (It lists every workspace's runs: match ours by id.) Near midnight the
    // runs may belong to yesterday's list: then the step is skipped.
    const todayStamp = await evaluate(
      `(() => { const d = new Date(), p = (n) => String(n).padStart(2, "0"); return d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()); })()`,
    );
    if (runs.some((r) => !r.id.startsWith(todayStamp))) {
      step(
        "the Jobs view's Today check skipped: the runs are not of today's date (midnight)",
      );
    } else {
      await until("today's activity lists the three runs", async () => {
        const who = await evaluate(
          `${json(runs.map((r) => r.id))}.map((id) => document.querySelector('${JOBS_SIDE} [data-activity-run="' + id + '"] [data-activity-who]')?.textContent ?? "")`,
        );
        return who.every((text) => text.includes("@"));
      });
      // Refresh must ask the shell again: the section counts the answers it
      // has shown (Tauri's invoke cannot be wrapped: it is read-only).
      const answers = () =>
        evaluate(
          `Number(document.querySelector("${JOBS_SIDE} [data-activity]")?.dataset.activityAnswers ?? 0)`,
        );
      const before = await answers();
      await clickOn(`${JOBS_SIDE} [data-activity-refresh]`);
      await until(
        "Refresh asked for today's activity again",
        async () => (await answers()) > before,
      );
      await until("today's activity still lists the runs after Refresh", () =>
        exists(`${JOBS_SIDE} [data-activity-run="${runs[0].id}"]`),
      );
      step("the Jobs view's Today lists the runs with who ran them");
    }
    const [hangRun, doneRun, refusedRun] = runs.map((r) => r.id);
    const view = RUN_TAB;
    const runRow = (id) => `${JOBS_SIDE} [data-run="${id}"]`;
    const hostState = (state) =>
      `${view} [data-run-host="Jobs/jobs-r1.yaml"][data-host-state=${state}]`;
    const runOutputText = () => text(`${view} [data-run-output]`);

    // Reopened from there, in its run's tab, still running.
    await clickOn(runRow(hangRun));
    await until("the running run's tab", () =>
      exists(`${view} [data-run-details="${hangRun}"]`),
    );
    await until("its host still running", () => exists(hostState("running")));

    // #77: the run in a window of its own, and back.
    await detachedRunWindow({ evaluate, exists, clickOn, run: hangRun, step });
    await until("the run's tab docked back", () =>
      exists(`${view} [data-run-details="${hangRun}"]`),
    );
    await until("its host still running, docked back", () =>
      exists(hostState("running")),
    );
    const runTab = await evaluate(
      `document.querySelector('${view} [data-run-details="${hangRun}"]').closest(".slot").dataset.tab`,
    );

    // A terminal to the device, and the run's tab in a pane of its own
    // beside it: the job's progress shows there while the user types.
    await showSideView(evaluate, "hosts");
    // The new session's tab, not one shown before it (an earlier terminal
    // to the same device also shows its prompt: taking that one, which
    // the new connection then replaced, failed the run now and then).
    const tabsBefore = await evaluate(
      `[...document.querySelectorAll("[data-tab-bar] [data-tab]")].map((t) => t.dataset.tab)`,
    );
    await doubleClick(hostRow);
    const sessionTab = await until("a new terminal on jobs-r1", async () => {
      const shown = await evaluate(`(() => {
        const slot = document.querySelector("${SHOWN_SESSION}");
        return slot && document.querySelector('[data-tab-bar] [data-tab="' + slot.dataset.tab + '"]')
          ? slot.dataset.tab : null;
      })()`);
      return shown !== null &&
        !tabsBefore.includes(shown) &&
        (await screen()).includes("lab-r1#")
        ? shown
        : null;
    });
    const tabBarOf = (tab) =>
      `document.querySelector('[data-tab-bar] [data-tab="${tab}"]').closest("[data-tab-bar]")`;
    await until(
      `the run's tab ${runTab} in a tab bar (tabs: ${await evaluate(`[...document.querySelectorAll("[data-tab-bar] [data-tab]")].map((t) => t.dataset.tab).join(",")`)})`,
      () => exists(`[data-tab-bar] [data-tab="${runTab}"]`),
    );
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${runTab}"]`);
    await until("the run's tab shown again", () =>
      exists(`${view} [data-run-details="${hangRun}"]`),
    );
    await paneTool(
      evaluate,
      tabBarOf(runTab),
      "split-right",
      "the run tab's pane",
    );
    await until("the run's tab in a pane of its own", () =>
      evaluate(
        `${tabBarOf(runTab)}.querySelectorAll("[data-tab]").length === 1`,
      ),
    );
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${sessionTab}"]`);
    await until("the terminal shown beside the run's tab", () =>
      evaluate(`(() => {
        const run = document.querySelector('.slot[data-tab="${runTab}"]');
        const session = document.querySelector('.slot[data-tab="${sessionTab}"]');
        return !run.hidden && session.matches("[data-active]") &&
          run.dataset.pane !== session.dataset.pane;
      })()`),
    );
    await type("echo beside\r");
    await until("the terminal answering beside the run's tab", async () =>
      /echo beside\s+beside\s+lab-r1#/.test(await screen()),
    );
    // Cancelled from the run's own window (opened beside the tab, #77),
    // the tab beside and that window show it at once; the terminal still
    // takes the keys.
    await showSideView(evaluate, "jobs");
    // Its runs are listed a moment after the view shows (in Windows Sandbox,
    // #139, the check made at once failed).
    await until("the Jobs view's cancel for the running job", () =>
      exists(`${JOBS_SIDE} [data-run-cancel="${hangRun}"]`),
    ).catch(() => fail("the Jobs view offers no cancel for the running job"));
    await evaluate(
      `window.__TAURI_INTERNALS__.invoke("window_detach_run", { workspace: ${json(await openRoot(evaluate))}, run: ${json(hangRun)} })`,
    );
    const other = await connectWindow(`run-${hangRun}`);
    const inWindow = (selector) =>
      other.evaluate(`!!document.querySelector(${json(selector)})`);
    const windowHost = (state) =>
      `[data-detached-run="${hangRun}"] [data-run-host="Jobs/jobs-r1.yaml"][data-host-state=${state}]`;
    await until("the run's window, running", () =>
      inWindow(windowHost("running")),
    );
    // The host reads "running" from the kept run at once; Cancel is offered
    // only once the window has the app's record of live jobs, a moment later.
    await until("the run's window offers Cancel", () =>
      inWindow("[data-run-action=cancel]"),
    );
    await mouseClick(other.evaluate, `[data-run-action=cancel]`);
    await until("the cancelled host, in its window", () =>
      inWindow(windowHost("cancelled")),
    );
    await until("the cancelled host, in the tab beside", () =>
      exists(hostState("cancelled")),
    );
    await other
      .evaluate(
        `window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: ${json(`run-${hangRun}`)} })`,
      )
      .catch(() => {});
    other.devtools.close();
    await until(
      "the run's window closed",
      async () => !(await windowOpen(`run-${hangRun}`)),
    );
    await until("the hang run ended", () =>
      exists(`${runRow(hangRun)}[data-run-state=ended]`),
    );
    await until("the cancelled host's output kept", async () =>
      (await runOutputText()).includes("lab-r1# hang"),
    );
    await until("the rail shows no job running", () =>
      exists('[data-rail=jobs][data-jobs-running="0"]'),
    );
    await type("echo still\r");
    await until("the terminal still answering", async () =>
      /echo still\s+still\s+lab-r1#/.test(await screen()),
    );
    await screenshot("job-run-beside-terminal");
    step(
      "the Jobs view lists the runs, running first; a run's tab in its own pane kept updating beside a terminal in use, and the job was cancelled from the run's own window, keeping its output",
    );
    await sessionAction(evaluate, "disconnect");
    await until(
      "the terminal beside closed",
      async () => (await status()) !== "Connected",
    );
    await closeTabOf(evaluate, `.slot[data-tab="${runTab}"]`);

    // The finished run: its output, and search across it.
    await clickOn(runRow(doneRun));
    await until("the done run's host", () => exists(hostState("done")));
    await until("the done run's output", async () =>
      (await runOutputText()).includes("site lab-site"),
    );
    await fillForm({ "run-search": "SITE LAB" }, `${view} [data-run-search]`);
    await until("the search hit", () =>
      exists(`${view} [data-search-hit="Jobs/jobs-r1.yaml"][data-count="2"]`),
    );
    await fillForm(
      { "run-search": "nowhere at all" },
      `${view} [data-run-search]`,
    );
    await until("no search hit", () => exists(`${view} [data-search-none]`));
    await screenshot("job-results");
    step("a kept run shows each host's output, and search finds the host");

    // The same host in two runs, compared line by line.
    await evaluate(`(() => {
      const select = document.querySelector("${view} [name=compare-new]");
      select.value = ${json(`${refusedRun}|Jobs/jobs-r1.yaml`)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until(
      "the compare button enabled",
      async () =>
        !(await evaluate(
          `document.querySelector("${view} [data-run-action=compare]").disabled`,
        )),
    );
    await clickOn(`${view} [data-run-action=compare]`);
    await until("the diff", () => exists(`${view} [data-diff]`));
    const diff = await evaluate(`(() => {
      const lines = [...document.querySelectorAll("${view} [data-diff-line]")];
      return {
        removed: lines.filter((l) => l.dataset.diffLine === "removed").map((l) => l.querySelector(".text").textContent),
        added: lines.filter((l) => l.dataset.diffLine === "added").length,
      };
    })()`);
    if (!diff.removed.includes("site lab-site") || diff.added !== 0) {
      fail(`the diff with the refused run: ${json(diff)}`);
    }
    step("one host's output from two runs compared as a line diff");

    // Saved to a folder: the description and one text file per host.
    const saveTo = mkdtempSync(join(tmpdir(), "enodix-job-export-"));
    try {
      await fillForm(
        { "run-export-folder": saveTo },
        `${view} [data-run-export]`,
      );
      await until("the run saved", () => exists(`${view} [data-run-notice]`));
      const saved = join(saveTo, doneRun);
      const hostFile = join(saved, "output", "Jobs", "jobs-r1.txt");
      if (
        !existsSync(join(saved, "run.yaml")) ||
        !existsSync(hostFile) ||
        !readFileSync(hostFile, "utf8").includes("site lab-site")
      ) {
        fail(`the saved run in ${saved} is not complete`);
      }
    } finally {
      rmSync(saveTo, { recursive: true, force: true });
    }
    step("Save to… copied the run to the chosen folder");

    // Deleted: gone from the list and from disk.
    const keptRuns = join(appData, "jobs");
    const runFolder = (id) =>
      readdirSync(keptRuns)
        .map((workspaceId) => join(keptRuns, workspaceId, id))
        .find((folder) => existsSync(folder));
    if (!runFolder(refusedRun)) fail("the refused run is not on disk");
    await clickOn(runRow(refusedRun));
    await until("the refused run selected", () =>
      exists(`${view} [data-run-details="${refusedRun}"]`),
    );
    await clickOn(`${view} [data-run-action=delete]`);
    await clickOn(`${view} [data-run-action=confirm-delete]`);
    await until(
      "the refused run gone from the list",
      async () => !(await exists(runRow(refusedRun))),
    );
    if (runFolder(refusedRun)) fail("the deleted run is still on disk");
    step("delete removed the run from the list and from disk");

    // The record beside the logs tells of the runs too (#495): the deleted
    // one is no fault, a changed output is named.
    const keptOutput = join(
      runFolder(doneRun),
      "output",
      "Jobs",
      "jobs-r1.txt",
    );
    const asKept = readFileSync(keptOutput);
    const checkRuns = async () => {
      await openPreferences(evaluate);
      await mouseClick(evaluate, `${PREFERENCES} [data-log-check-run]`);
      await until(
        "the check of the logs and the job runs",
        () => exists(`${PREFERENCES} [data-log-check]`),
        60_000,
      );
      const said = await text(`${PREFERENCES} [data-log-check]`);
      await closePreferences(evaluate);
      return said;
    };
    const asRecorded = await checkRuns();
    if (
      !/and \d+ job runs? unchanged/.test(asRecorded) ||
      !/\d+ job runs? deleted by hand or by age/.test(asRecorded) ||
      asRecorded.includes("jobs/")
    ) {
      fail(`the check of the job runs says: ${asRecorded}`);
    }
    writeFileSync(keptOutput, "site other-site\n");
    const notAsRecorded = await checkRuns();
    writeFileSync(keptOutput, asKept);
    if (!notAsRecorded.includes(`${doneRun}/output/Jobs/jobs-r1.txt`)) {
      fail(`the check does not name a changed output: ${notAsRecorded}`);
    }
    step(
      "the check of the logs counts the job runs as recorded, takes the deleted one for no fault, and names an output that was changed",
    );

    // Run again: the same snippet and answers on the same host, planned
    // anew, at pre-flight.
    await clickOn(runRow(doneRun));
    await until("the done run selected", () =>
      exists(`${view} [data-run-details="${doneRun}"]`),
    );
    await clickOn(`${view} [data-run-action=again]`);
    await until("the run-again pre-flight", () => atStep("preflight"));
    const again = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-host]")].map((r) => r.dataset.jobHost)`,
    );
    if (json(again) !== json(["Jobs/jobs-r1.yaml"])) {
      fail(`run again would run on ${json(again)}`);
    }
    if (!(await exists(`${dialog} [data-job-production]`))) {
      fail("run again did not ask about the production host");
    }
    step("Run again planned the same step and target and showed pre-flight");
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    await closeTabOf(evaluate, `.slot[data-tab] [data-run-tab="${doneRun}"]`);
    await showSideView(evaluate, "hosts");

    // Config backup: a host driven by eos (which ignores the device's
    // changing `! Time:` line), backed up twice for one version, then
    // again after its configuration changed for a second one and a diff.
    writeFileSync(backupHostFile, "address: 127.0.0.1\nplatform: eos\n");
    const backupHost = "Jobs/jobs-b1.yaml";
    const backupRow = `nav [data-host="${backupHost}"]`;
    await until("jobs-b1 in the tree", () => exists(backupRow));
    await sendWaitingLogins(evaluate, "jobs-b1");
    await clickOn(backupRow);
    await showDetails(evaluate);
    await until("jobs-b1's side panel", () => exists(".side [data-host-menu]"));
    const backUp = async () => {
      await hostAction(evaluate, "back-up");
      await until("the backup pre-flight", async () =>
        exists(
          `${dialog}[data-step=preflight] [data-job-host="${backupHost}"]`,
        ),
      );
      if (!(await exists(`${dialog} [data-job-backup-note]`))) {
        fail("the backup pre-flight does not say how sensitive backups are");
      }
      await until(
        "the backup's start button enabled",
        async () => !(await startDisabled()),
      );
      await clickOn(`${dialog} [data-job=start]`);
      await until("the backup finished", () =>
        exists(`${dialog} [data-job-progress][data-finished]`),
      );
      const result = await evaluate(`(() => {
        const row = document.querySelector('${dialog} [data-job-result="${backupHost}"]');
        const backup = row.querySelector("[data-job-backup]");
        return {
          state: row.dataset.hostState,
          reason: row.querySelector("[data-job-reason]")?.textContent ?? "",
          backup: backup?.dataset.jobBackup ?? null,
          version: backup?.dataset.version ?? null,
        };
      })()`);
      await clickOn(`${dialog} [data-job=close]`);
      await until("the job tab closed", async () => !(await exists(dialog)));
      if (result.state !== "done") fail(`the backup failed: ${json(result)}`);
      return result;
    };
    // The Backups side view (#70): what each backed-up host's last
    // backup did; the Hosts view and the host's details come back after.
    const backupsView = "[data-side-view=backups] [data-backups-view]";
    const backupsEntry = async (expected) => {
      await showSideView(evaluate, "backups");
      const entry = await until(
        `jobs-b1 in the backups view (${expected})`,
        () =>
          evaluate(`(() => {
          const row = document.querySelector('${backupsView} [data-backup-host="${backupHost}"]');
          return row?.dataset.last === ${json(expected)} &&
            { last: row.dataset.last, versions: Number(row.dataset.versions), newest: row.dataset.newest };
        })()`),
      );
      return entry;
    };
    const backToHost = async () => {
      await showSideView(evaluate, "hosts");
      await clickOn(backupRow);
      await showDetails(evaluate);
      await until("jobs-b1's side panel", () =>
        exists(".side [data-host-menu]"),
      );
    };
    if (!existsSync(join(appData, "configs"))) {
      await showSideView(evaluate, "backups");
      await until("the empty backups view", () =>
        exists(`${backupsView} [data-backups-empty]`),
      );
      if (!(await exists(`${backupsView} [data-backups-back-up]`))) {
        fail("the empty backups view offers no backup of a folder");
      }
      // It offers a folder's backup: the Jobs folder, at its pre-flight.
      await evaluate(`(() => {
        const select = document.querySelector("${backupsView} [name=backups-folder]");
        select.value = "Jobs";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      await clickOn(`${backupsView} [data-backups-back-up]`);
      await until("the folder backup's pre-flight", () =>
        exists(
          `${dialog}[data-step=preflight] [data-job-host="${backupHost}"]`,
        ),
      );
      await clickOn(`${dialog} [data-job=dismiss]`);
      await until("the job tab closed", async () => !(await exists(dialog)));
      step("the empty backups view says how backups are made and offers one");
      await backToHost();
    }
    const first = await backUp();
    if (first.backup !== "saved") fail(`the first backup: ${json(first)}`);
    const firstEntry = await backupsEntry("first");
    if (firstEntry.versions !== 1 || firstEntry.newest !== first.version) {
      fail(`the backups view after the first backup: ${json(firstEntry)}`);
    }
    await backToHost();
    const second = await backUp();
    if (second.backup !== "unchanged" || second.version !== first.version) {
      fail(`a second backup of an unchanged device: ${json(second)}`);
    }
    // The view refreshes: the last backup changed nothing.
    const secondEntry = await backupsEntry("unchanged");
    if (secondEntry.versions !== 1) {
      fail(`the backups view after an unchanged backup: ${json(secondEntry)}`);
    }
    await screenshot("backups-view");
    await backToHost();
    step("the backups view lists the host with what its last backup did");
    // The versions kept (not the view's note of an unchanged backup).
    const kept = () => {
      const root = join(appData, "configs");
      if (!existsSync(root)) return [];
      return readdirSync(root).flatMap((id) => {
        const folder = join(root, id, "Jobs", "jobs-b1");
        return existsSync(folder)
          ? readdirSync(folder).filter((name) => name.endsWith(".txt"))
          : [];
      });
    };
    if (kept().length !== 1) fail(`versions on disk: ${json(kept())}`);
    await screenshot("config-backup");
    step(
      "two backups of an unchanged device kept one version, outside the workspace",
    );

    // The device's configuration changes (a snippet job), and the next
    // backup keeps a second version.
    await hostAction(evaluate, "run-snippet");
    await until("the run-snippet tab on jobs-b1", () => atStep("snippet"));
    await pickSnippet("Job configure");
    await until("the configure snippet shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes(
        "configure interface",
      ),
    );
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the configure pre-flight", () => atStep("preflight"));
    await clickOn(`${dialog} [data-job=start]`);
    await until("the configure job finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    if (
      !(await exists(
        `${dialog} [data-job-result="${backupHost}"][data-host-state=done]`,
      ))
    ) {
      fail("the configure snippet did not run");
    }
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    const third = await backUp();
    if (third.backup !== "saved" || third.version === first.version) {
      fail(`a backup of a changed device: ${json(third)}`);
    }
    if (kept().length !== 2) fail(`versions on disk: ${json(kept())}`);
    step("a changed configuration was kept as a second version");

    // The history, in its tab from the backups view (now "changed"): both
    // versions, the text without the prompt, a diff, and Save to….
    const thirdEntry = await backupsEntry("changed");
    if (thirdEntry.versions !== 2 || thirdEntry.newest !== third.version) {
      fail(`the backups view after a changed backup: ${json(thirdEntry)}`);
    }
    // (The host is checked apart: selectors here go inside quoted strings.)
    const history = ".slot.view:not([hidden]) [data-view=config-history]";
    await clickOn(`${backupsView} [data-backup-host="${backupHost}"]`);
    await until("the config history tab", () =>
      exists(`${history} [data-config-version]`),
    );
    if (await exists("[data-dialog=config-history]")) {
      fail("the config history is still a dialog");
    }
    if (
      (await evaluate(
        `document.querySelector(${json(history)}).dataset.host`,
      )) !== backupHost
    ) {
      fail("the config history tab shows another host");
    }
    if (!(await exists(`${history} [data-config-sensitive]`))) {
      fail("the config history does not say how sensitive backups are");
    }
    const versions = await evaluate(
      `[...document.querySelectorAll("${history} [data-config-version]")].map((b) => b.dataset.configVersion)`,
    );
    if (json(versions) !== json([third.version, first.version])) {
      fail(`the versions listed: ${json(versions)}`);
    }
    await until("the newest version's text", async () =>
      (await text(`${history} [data-config-text]`)).includes(
        "interface Loopback9",
      ),
    );
    const shown = await text(`${history} [data-config-text]`);
    // No prompt, so no echo line either (`lab-r1# show running-config`).
    if (shown.includes("lab-r1#") || !shown.startsWith("! Command:")) {
      fail(`the version holds more than the configuration: ${json(shown)}`);
    }
    await clickOn(`${history} [data-config-action=show-changes]`);
    await until("the versions' diff", () => exists(`${history} [data-diff]`));
    const added = await evaluate(
      `[...document.querySelectorAll('${history} [data-diff-line="added"] .text')].map((l) => l.textContent)`,
    );
    if (!added.includes("interface Loopback9")) {
      fail(`the diff of the two versions adds ${json(added)}`);
    }
    await screenshot("config-history");
    step("the host's config history lists both versions and diffs them");

    // Search every host's latest configuration (#163): literal and
    // case-insensitive first, then with Match case, then as a regex.
    const searchPanel = `${history} [data-config-search]`;
    await clickOn(`${history} [data-config-action=search-toggle]`);
    await until("the search panel", () => exists(searchPanel));
    const findHits = () =>
      evaluate(
        `[...document.querySelectorAll(${json(`${searchPanel} [data-config-match]`)})].map((m) => ({ host: m.dataset.host, line: m.dataset.line, text: m.querySelector("[data-config-match-text]").textContent }))`,
      );
    const searchFor = async (query, label) => {
      await fillForm({ "config-search-query": query }, `${searchPanel} form`);
      await until(label, () =>
        exists(`${searchPanel} [data-config-search-summary]`),
      );
    };
    const toggleOption = (name) =>
      evaluate(
        `document.querySelector(${json(`${searchPanel} [name=${name}]`)}).click()`,
      );
    await searchFor("INTERFACE LOOPBACK9", "the search's result");
    const hits = await findHits();
    if (
      hits.length !== 1 ||
      hits[0].host !== backupHost ||
      hits[0].text !== "interface Loopback9" ||
      !(Number(hits[0].line) > 0)
    ) {
      fail(`the search found ${json(hits)}`);
    }
    await toggleOption("config-search-case");
    await searchFor("INTERFACE LOOPBACK9", "the case-sensitive result");
    await until(
      "no hit with Match case",
      async () => (await findHits()).length === 0,
    );
    await toggleOption("config-search-case");
    await toggleOption("config-search-regex");
    await searchFor("^interface Loopback[0-9]$", "the regex result");
    await until(
      "a hit for the regex",
      async () => (await findHits()).length === 1,
    );
    await screenshot("config-search");
    step(
      "the config search found the line across hosts, ignoring case unless asked, literally or as a regex",
    );

    // Compare two hosts' latest versions (#163): a second host with a
    // version of its own, until it is removed again.
    const otherHostFile = join(folder, "jobs-c1.yaml");
    const otherHostId = "Jobs/jobs-c1.yaml";
    const otherHistory = readdirSync(join(appData, "configs"))
      .map((id) => join(appData, "configs", id, "Jobs", "jobs-c1"))
      .find((_, index, all) => existsSync(join(all[index], "..", "jobs-b1")));
    if (!otherHistory) fail("the history folder of a second host is unknown");
    try {
      writeFileSync(otherHostFile, "address: 127.0.0.1\nplatform: eos\n");
      mkdirSync(otherHistory, { recursive: true });
      writeFileSync(
        join(otherHistory, "2026-01-01_00-00-00Z.txt"),
        "hostname jobs-c1\ninterface Loopback9\n",
      );
      await until("the second host to compare with", () =>
        exists(
          `${history} [name=config-other-host] option[value="${otherHostId}"]`,
        ),
      );
      // jobs-c1 was written on disk: its login waits in the card (#343).
      await sendWaitingLogins(evaluate, "jobs-c1");
      await clickOn(`${history} [data-config-action=compare-host]`);
      await until("the hosts' diff", () =>
        exists(`${history} [data-diff-caption]`),
      );
      const caption = await text(`${history} [data-diff-caption]`);
      const addedLines = await evaluate(
        `[...document.querySelectorAll('${history} [data-diff-line="added"] .text')].map((l) => l.textContent)`,
      );
      if (
        !caption.includes("jobs-b1") ||
        !caption.includes("jobs-c1") ||
        !addedLines.includes("hostname jobs-c1")
      ) {
        fail(
          `the diff of two hosts: ${json(caption)} adds ${json(addedLines)}`,
        );
      }
      await screenshot("config-compare-hosts");
      step(
        "two hosts' latest configurations were compared in the history's diff",
      );
    } finally {
      rmSync(otherHostFile, { force: true });
      rmSync(otherHistory, { recursive: true, force: true });
    }
    await until(
      "the second host gone from the comparison",
      async () => !(await exists(`${history} [name=config-other-host]`)),
    );
    await clickOn(`${history} [data-config-action=search-toggle]`);

    const saveConfigTo = mkdtempSync(join(tmpdir(), "enodix-config-export-"));
    try {
      await fillForm(
        { "config-export-folder": saveConfigTo },
        `${history} [data-config-export]`,
      );
      await until("the version saved", () =>
        exists(`${history} [data-config-notice]`),
      );
      const savedFile = join(saveConfigTo, `jobs-b1_${third.version}.txt`);
      if (
        !existsSync(savedFile) ||
        !readFileSync(savedFile, "utf8").includes("interface Loopback9")
      ) {
        fail(`the saved version ${savedFile} is not there`);
      }
    } finally {
      rmSync(saveConfigTo, { recursive: true, force: true });
    }
    step("Save to… wrote the version's text to the chosen folder");
    // From the details and the context menu: the same tab, never a second.
    const historyTabs = () =>
      evaluate(
        `document.querySelectorAll('.slot.view [data-view=config-history][data-host="${backupHost}"]').length`,
      );
    await backToHost();
    await hostAction(evaluate, "config-history");
    await until("the history tab from the details", () => exists(history));
    await mouseClick(evaluate, backupRow, { button: "right" });
    await until("the host's context menu", () =>
      exists("[role=menu] [data-menu=config-history]"),
    );
    await clickOn("[role=menu] [data-menu=config-history]");
    await until("the history tab from the context menu", () => exists(history));
    if ((await historyTabs()) !== 1) {
      fail(`the host has ${await historyTabs()} config history tabs`);
    }
    step("the host's history opens in one tab from the view, details and menu");

    // In a window of its own (#78): the tab closes; the window has the
    // versions, the text, a diff, copy, save and back up now, and stays
    // open while a backup on login keeps a new version below.
    const configLabel = `config-${Buffer.from(backupHost, "utf8").toString("hex")}`;
    const inConfigWindow = "[data-detached=configs] [data-view=config-history]";
    await clickOn(`${history} [data-config-action=detach]`);
    await until(
      "the history's tab closed",
      async () => !(await exists(history)),
    );
    let configWindow = await connectWindow(configLabel);
    const inside = (selector) =>
      configWindow.evaluate(
        `!!document.querySelector(${json(`${inConfigWindow} ${selector}`)})`,
      );
    const windowVersions = () =>
      configWindow.evaluate(
        `[...document.querySelectorAll(${json(`${inConfigWindow} [data-config-version]`)})].map((b) => b.dataset.configVersion)`,
      );
    await until("the history in its window", async () =>
      (
        await configWindow.evaluate(
          `document.querySelector(${json(`${inConfigWindow} [data-config-text]`)})?.textContent ?? ""`,
        )
      ).includes("interface Loopback9"),
    );
    if (json(await windowVersions()) !== json(versions)) {
      fail(`the history's window lists ${json(await windowVersions())}`);
    }
    await checkContrast(configWindow.evaluate, "config history window");
    if (
      (await configWindow.evaluate(
        `document.querySelector("[data-detached=configs]").dataset.detachedHost`,
      )) !== backupHost
    ) {
      fail("the history's window shows another host");
    }
    for (const selector of [
      "[data-config-action=copy]:not([disabled])",
      "[data-config-export]",
      "[data-config-action=back-up]",
      "[data-config-action=dock]",
      "[data-config-sensitive]",
    ]) {
      if (!(await inside(selector)))
        fail(`the history's window lacks ${selector}`);
    }
    for (const selector of [
      "[data-rail]",
      ".terminal",
      "[data-config-action=detach]",
    ]) {
      if (
        await configWindow.evaluate(
          `!!document.querySelector(${json(selector)})`,
        )
      )
        fail(`the history's window shows ${selector}`);
    }
    await mouseClick(
      configWindow.evaluate,
      `${inConfigWindow} [data-config-action=show-changes]`,
    );
    await until("the diff in the history's window", async () =>
      (
        await configWindow.evaluate(
          `[...document.querySelectorAll('${inConfigWindow} [data-diff-line="added"] .text')].map((l) => l.textContent)`,
        )
      ).includes("interface Loopback9"),
    );
    await screenshot("config-history-window");
    step(
      "the config history opened in a window of its own (its tab closed) with versions, text, diff, copy, save and back up now",
    );
    // Back up now there opens the backup's tab in the main window.
    await mouseClick(
      configWindow.evaluate,
      `${inConfigWindow} [data-config-action=back-up]`,
    );
    await until("the backup's pre-flight in the main window", () =>
      exists(`${dialog}[data-step=preflight] [data-job-host="${backupHost}"]`),
    );
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    step(
      "Back up now in the history's window opened the backup in the main window",
    );
    await clickOn(backupRow);
    await showDetails(evaluate);

    // Back up on login: on for the host, each connection checks the
    // configuration over a second channel, showing nothing in the terminal.
    await openHostEditor(evaluate);
    await editHostField(evaluate, "[name=setting-backup_on_login]", "on");
    // The config history's retention (#163): rows in the same panel.
    await editHostField(evaluate, "[name=setting-backup_keep_versions]", "5");
    await editHostField(evaluate, "[name=setting-backup_keep_days]", "30");
    // The session log's rotation, retention and raw log (#152).
    await editHostField(evaluate, "[name=setting-log_rotate_daily]", "off");
    await editHostField(evaluate, "[name=setting-log_max_size]", "5");
    await editHostField(evaluate, "[name=setting-log_keep_days]", "14");
    await editHostField(evaluate, "[name=setting-log_raw]", "on");
    await saveHostEdits(evaluate);
    await until("backup on login set on the host", () =>
      readFileSync(backupHostFile, "utf8").includes("backup_on_login: true"),
    );
    {
      const written = readFileSync(backupHostFile, "utf8");
      if (
        !written.includes("backup_keep_versions: 5") ||
        !written.includes("backup_keep_days: 30")
      ) {
        fail(`the retention settings were not written: ${json(written)}`);
      }
      step(
        "the host editor sets how many versions and days the config history keeps",
      );
      for (const line of [
        "log_rotate_daily: false",
        "log_max_size: 5",
        "log_keep_days: 14",
        "log_raw: true",
      ]) {
        if (!written.includes(line)) {
          fail(`the log settings were not written (${line}): ${json(written)}`);
        }
      }
      step(
        "the host editor sets the session log's rotation at midnight and at a size, how many days it is kept and the raw log",
      );
    }
    if (
      !(await exists(`${HOST_EDITOR} [data-setting-note="backup_on_login"]`))
    ) {
      fail("the setting does not say where it does not apply");
    }
    // A workspace's retention deletes nothing until allowed on this
    // computer (#357): each value is asked about under its setting.
    for (const setting of [
      "backup_keep_versions",
      "backup_keep_days",
      "log_keep_days",
    ]) {
      const ask = `${HOST_EDITOR} [data-retention-ask="${setting}"]`;
      await until(`the retention question of ${setting}`, () => exists(ask));
      await clickOn(`${HOST_EDITOR} [data-retention-allow="${setting}"]`);
      await until(
        `the retention question of ${setting} gone once allowed`,
        async () => !(await exists(ask)),
      );
    }
    {
      const kept = readFileSync(join(appData, "approvals.json"), "utf8");
      for (const kind of ["backupVersions", "backupDays", "logDays"]) {
        if (!kept.includes(kind)) {
          fail(`the retention ${kind} was not approved: ${kept}`);
        }
      }
    }
    step(
      "the host editor asks before a workspace's retention deletes history or logs, and Allow approves it on this computer",
    );
    await closeHostEditor(evaluate);
    const loginBackup = `${SHOWN_SESSION} [data-login-backup]`;
    const backupMarker = () =>
      evaluate(`(() => {
        const marker = document.querySelector(${json(loginBackup)});
        return marker
          ? { kind: marker.dataset.loginBackup, version: marker.dataset.version ?? null, title: marker.title }
          : null;
      })()`);
    await doubleClick(backupRow);
    await until("jobs-b1's prompt in a terminal", async () =>
      (await screen()).includes("lab-r1#"),
    );
    // The setting is the workspace's (#89): the first backup on login of
    // the host asks, naming what it sends, and sends nothing until then.
    const question = `${SHOWN_SESSION} [data-login-backup-question]`;
    await until("the backup on login's question", () => exists(question));
    if ((await backupMarker())?.kind !== "asking") {
      fail(`the header while the backup asks: ${json(await backupMarker())}`);
    }
    const asked = await evaluate(
      `[...document.querySelectorAll(${json(`${question} [data-login-backup-command]`)})].map((c) => c.textContent)`,
    );
    if (!asked.includes("show running-config")) {
      fail(`the question names ${json(asked)}`);
    }
    await screenshot("backup-on-login-question");
    await clickOn(`${question} [data-login-backup-decision=always]`);
    await until("the question answered", async () => !(await exists(question)));
    if (
      !readFileSync(join(appData, "approvals.json"), "utf8").includes("jobs-b1")
    ) {
      fail("the answer was not kept in the data folder");
    }
    step(
      "the first backup on login asked, naming its commands, and the answer was kept on this computer",
    );
    await until("the backup on login", async () =>
      ["saved", "unchanged", "failed"].includes((await backupMarker())?.kind),
    );
    const unchanged = await backupMarker();
    if (unchanged.kind !== "unchanged" || unchanged.version !== third.version) {
      fail(`the backup on login of an unchanged device: ${json(unchanged)}`);
    }
    await checkHeaderLine(evaluate, SHOWN_SESSION, [
      "[data-login-backup=unchanged]",
    ]);
    if ((await screen()).includes("running-config")) {
      fail("the backup on login showed in the terminal");
    }
    // Changed in the terminal; the next connection keeps a new version.
    await type("configure interface Loopback10\r");
    await until("the configure line answered", async () =>
      (await screen()).match(/Loopback10\s+lab-r1#/),
    );
    await type("exit\r");
    await until("the session ended", () =>
      exists(`${SHOWN_SESSION} [data-session-ended]`),
    );
    await type("\r");
    await until("a new backup on login after reconnecting", async () => {
      const marker = await backupMarker();
      return marker?.kind === "saved" && marker.version !== third.version;
    });
    if (kept().length !== 3) fail(`versions on disk: ${json(kept())}`);
    if ((await screen()).includes("running-config")) {
      fail("the backup on login showed in the terminal");
    }
    if (await exists(`${SHOWN_SESSION} [data-login-backup-failed]`)) {
      fail("a successful backup on login showed a failure notice");
    }
    await screenshot("backup-on-login");
    step(
      "back up on login: unchanged on connecting, a new version after a change and a reconnect, nothing in the terminal",
    );
    // The history's window refreshed: the new version, shown first.
    const loginVersion = (await backupMarker()).version;
    await until("the history's window listing the new version", async () => {
      const listed = await windowVersions();
      return listed.length === 3 && listed[0] === loginVersion;
    });
    await until("the new version's text in the window", () =>
      inside(`[data-config-text="${loginVersion}"]`),
    );
    step(
      "the history's window refreshed when the backup on login kept a version",
    );
    // A backup on login that fails says why in a quiet bar (#127: untested
    // until then): the host's history folder is a file for a moment.
    const historyFolder = readdirSync(join(appData, "configs"))
      .map((id) => join(appData, "configs", id, "Jobs", "jobs-b1"))
      .find((folder) => existsSync(folder));
    if (!historyFolder) fail("jobs-b1 has no history folder");
    const failedBar = `${SHOWN_SESSION} [data-login-backup-failed]`;
    renameSync(historyFolder, `${historyFolder}.aside`);
    writeFileSync(historyFolder, "not a folder\n");
    try {
      await type("exit\r");
      await until("the session ended", () =>
        exists(`${SHOWN_SESSION} [data-session-ended]`),
      );
      await type("\r");
      await until(
        "the failed backup on login",
        async () => (await backupMarker())?.kind === "failed",
      );
      await until("the failure's bar", () => exists(failedBar));
      const said = await evaluate(
        `document.querySelector(${json(`${failedBar} .reason`)})?.textContent ?? ""`,
      );
      if (!said.startsWith("The backup on login failed: ") || said.length < 40)
        fail(`the failure's bar says ${json(said)}`);
      await screenshot("backup-on-login-failed");
      await clickOn(`${failedBar} [data-login-backup-dismiss]`);
      await until(
        "the failure's bar dismissed",
        async () => !(await exists(failedBar)),
      );
    } finally {
      rmSync(historyFolder, { force: true });
      renameSync(`${historyFolder}.aside`, historyFolder);
    }
    step(
      "a backup on login that failed said why in a bar, which Dismiss closed",
    );
    await sessionAction(evaluate, "disconnect");
    await until(
      "the backed-up session closed",
      async () => (await status()) !== "Connected",
    );
    // Closing the history's window, then opening it again and docking it
    // back: the history is a tab in the main window again.
    await configWindow
      .evaluate(
        `window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: ${json(configLabel)} })`,
      )
      .catch(() => {});
    configWindow.devtools.close();
    await until(
      "the history's window closed",
      async () => !(await windowOpen(configLabel)),
    );
    if (await exists(history)) fail("closing the window opened a tab");
    await evaluate(
      `window.__TAURI_INTERNALS__.invoke("window_detach_configs", { workspace: ${json(await openRoot(evaluate))}, host: ${json(backupHost)} })`,
    );
    configWindow = await connectWindow(configLabel);
    await until("the history's window again", () =>
      inside(`[data-config-version="${loginVersion}"]`),
    );
    await mouseClick(
      configWindow.evaluate,
      `${inConfigWindow} [data-config-action=dock]`,
      { mayClose: true },
    );
    configWindow.devtools.close();
    await until("the history docked back as a tab", () =>
      exists(`${history} [data-config-version="${loginVersion}"]`),
    );
    await until(
      "the history's window gone",
      async () => !(await windowOpen(configLabel)),
    );
    step(
      "closing the history's window closed only it; Dock back opened the history as a tab again",
    );

    // Renamed (#99): its session logs and its config versions follow it
    // to the new path, and its open history tab shows them under it.
    const logsOf = (name) =>
      join(
        workspaceLogs(join(appData, "logs"), basename(workspace)),
        "Jobs",
        name,
      );
    const logsBefore = existsSync(logsOf("jobs-b1"))
      ? readdirSync(logsOf("jobs-b1"))
      : [];
    if (logsBefore.length === 0) fail("jobs-b1 has no session log");
    const versionsOf = (name) => {
      const root = join(appData, "configs");
      return readdirSync(root).flatMap((id) => {
        const folder = join(root, id, "Jobs", name);
        return existsSync(folder)
          ? readdirSync(folder).filter((file) => file.endsWith(".txt"))
          : [];
      });
    };
    const versionsBefore = versionsOf("jobs-b1");
    await backToHost();
    await editHost(evaluate, [["[name=name]", "jobs-b2"]]);
    await until(
      "the renamed host file",
      () => existsSync(renamedHostFile) && !existsSync(backupHostFile),
    );
    await until("the history tab following the host", () =>
      exists(
        `${history}[data-host="Jobs/jobs-b2.yaml"] [data-config-version="${loginVersion}"]`,
      ),
    );
    if (json(versionsOf("jobs-b2")) !== json(versionsBefore)) {
      fail(`versions after the rename: ${json(versionsOf("jobs-b2"))}`);
    }
    if (versionsOf("jobs-b1").length !== 0) {
      fail("versions were left under the old name");
    }
    const logsAfter = existsSync(logsOf("jobs-b2"))
      ? readdirSync(logsOf("jobs-b2"))
      : [];
    if (json(logsAfter) !== json(logsBefore) || existsSync(logsOf("jobs-b1"))) {
      fail(`logs after the rename: ${json(logsAfter)}`);
    }
    if (await exists("[data-move-report]")) {
      fail("the rename reported history left behind");
    }
    await showSideView(evaluate, "backups");
    await until("the renamed host in the backups view", () =>
      exists(
        `${backupsView} [data-backup-host="Jobs/jobs-b2.yaml"][data-versions="${versionsBefore.length}"]`,
      ),
    );
    await screenshot("renamed-host-history");
    step(
      "renaming a host kept its session logs and config versions, and its history tab followed it",
    );
    await closeTabOf(evaluate, history);

    // A password one host refuses is not sent to the others (#488): two
    // hosts, both of them the device, with a profile whose password is
    // wrong. In a folder of their own, removed after.
    await newProfile(evaluate);
    await fillForm(
      {
        "profile-name": "jobs-refused",
        "profile-username": USERNAME,
        "profile-password": `${PASSWORD}-changed`,
      },
      `${profilesDialog} form`,
    );
    await until("the profile with the wrong password listed", () =>
      exists(`${profilesDialog} [data-profile="jobs-refused"]`),
    );
    await showSideView(evaluate, "hosts");
    const refusedFolder = join(workspace, "RefusedJobs");
    mkdirSync(refusedFolder, { recursive: true });
    writeFileSync(
      join(refusedFolder, "_folder.yaml"),
      `platform: frr\ncredential_profile: jobs-refused\nport: ${DEVICE_PORT}\n`,
    );
    for (const name of ["refused-1", "refused-2"])
      writeFileSync(
        join(refusedFolder, `${name}.yaml`),
        "address: 127.0.0.1\n",
      );
    const refusedRow = 'nav button[data-item=folder][data-path="RefusedJobs"]';
    await until("the RefusedJobs folder in the tree", () => exists(refusedRow));
    await sendWaitingLogins(evaluate, "the RefusedJobs hosts");
    await clickOn(refusedRow);
    await showDetails(evaluate);
    await until("the RefusedJobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the RefusedJobs folder's run-snippet tab", () =>
      atStep("snippet"),
    );
    await pickSnippet("Job hang");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the refused job's pre-flight", () => atStep("preflight"));
    const goesOnAnyway = () =>
      evaluate(
        `document.querySelector("${dialog} [name=job-go-on-anyway]")?.checked ?? null`,
      );
    if ((await goesOnAnyway()) !== false)
      fail(`Go on anyway starts as ${await goesOnAnyway()}`);
    await clickOn(`${dialog} [data-job=start]`);
    await until("the refused job finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    const held = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-result]")].map((r) => ({ id: r.dataset.jobResult, state: r.dataset.hostState, reason: r.querySelector("[data-job-reason]")?.textContent ?? "" }))`,
    );
    const tried = held.find(({ state }) => state === "failed");
    const notTried = held.find(({ state }) => state === "notTried");
    const triedName = tried?.id.replace(/^RefusedJobs\/|\.yaml$/g, "");
    if (
      held.length !== 2 ||
      !tried ||
      notTried?.reason !== `${triedName} refused the password`
    )
      fail(`a refused password ended the job ${json(held)}`);
    await screenshot("job-not-tried");
    step(
      "a job whose first host refused the password did not try the other, and says which host refused it (#488)",
    );
    await clickOn(`${dialog} [data-job=anyway]`);
    await until("Go on anyway's pre-flight", () => atStep("preflight"));
    const plannedAgain = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-host]")].map((r) => r.dataset.jobHost)`,
    );
    if (json(plannedAgain) !== json([notTried.id]))
      fail(`Go on anyway would run on ${json(plannedAgain)}`);
    step("Go on anyway plans the job again for the host that was not tried");
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the refused job's results again", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    await clickOn(`${dialog} [data-job=close]`);
    await until(
      "the refused job's tab closed",
      async () => !(await exists(dialog)),
    );
    rmSync(refusedFolder, { recursive: true, force: true });
    await until(
      "the RefusedJobs folder gone",
      async () => !(await exists(refusedRow)),
    );

    // Two consoles that take the password and say nothing: the second host
    // waits for the first and names it, and is not sent the password once
    // the job is cancelled (#622).
    let passwords = 0;
    const quietConsole = createTcpServer((socket) => {
      let lines = 0;
      socket.on("error", () => {});
      socket.on("data", (data) => {
        // Telnet's own bytes hold no carriage return.
        for (const byte of data) {
          if (byte !== 13) continue;
          lines += 1;
          if (lines === 1) socket.write("\r\nPassword: ");
          if (lines === 2) passwords += 1;
        }
      });
      socket.write("\r\nUsername: ");
    });
    await new Promise((resolve) =>
      quietConsole.listen(0, "127.0.0.1", resolve),
    );
    const quietPort = quietConsole.address().port;
    connections.allow(quietPort);
    const quietFolder = join(workspace, "QuietJobs");
    mkdirSync(quietFolder, { recursive: true });
    writeFileSync(
      join(quietFolder, "_folder.yaml"),
      `platform: frr\ncredential_profile: jobs-refused\nport: ${quietPort}\n`,
    );
    for (const name of ["quiet-1", "quiet-2"])
      writeFileSync(
        join(quietFolder, `${name}.yaml`),
        "address: 127.0.0.1\nprotocol: telnet\nanswer_login: true\n",
      );
    const quietRow = 'nav button[data-item=folder][data-path="QuietJobs"]';
    await until("the QuietJobs folder in the tree", () => exists(quietRow));
    await sendWaitingLogins(evaluate, "the QuietJobs hosts");
    await clickOn(quietRow);
    await showDetails(evaluate);
    await until("the QuietJobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the QuietJobs folder's run-snippet tab", () =>
      atStep("snippet"),
    );
    await pickSnippet("Job hang");
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the quiet job's pre-flight", () => atStep("preflight"));
    await clickOn(`${dialog} [data-job=start]`);
    const quietRows = () =>
      evaluate(
        `[...document.querySelectorAll("${dialog} [data-job-result]")].map((r) => ({ id: r.dataset.jobResult, state: r.dataset.hostState, waits: r.querySelector("[data-job-waits]")?.textContent ?? null }))`,
      );
    const waiting = await until(
      "a host that names the one it waits for",
      async () => {
        const rows = await quietRows();
        return passwords > 0 && rows.some(({ waits }) => waits) ? rows : null;
      },
    );
    const waits = waiting.filter((row) => row.waits);
    const trying = waiting.find((row) => !row.waits);
    const tryingName = trying?.id.replace(/^QuietJobs\/|\.yaml$/g, "");
    if (
      waiting.length !== 2 ||
      waits.length !== 1 ||
      waits[0].waits !== `waits for ${tryingName} to accept the same password`
    )
      fail(`the hosts of a job that wait for a login: ${json(waiting)}`);
    await screenshot("job-waits");
    await clickOn(`${dialog} [data-job=cancel]`);
    await until("the quiet job cancelled", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    // What was on its way arrives.
    await sleep(1000);
    const quieted = await quietRows();
    if (
      passwords !== 1 ||
      quieted.some(({ state, waits }) => state !== "cancelled" || waits)
    )
      fail(`${passwords} passwords, and after Cancel ${json(quieted)}`);
    step(
      "a host of a job named the one whose login it waited for, and was not sent the password after Cancel (#622)",
    );
    await clickOn(`${dialog} [data-job=close]`);
    await until(
      "the quiet job's tab closed",
      async () => !(await exists(dialog)),
    );
    quietConsole.close();
    rmSync(quietFolder, { recursive: true, force: true });
    await until(
      "the QuietJobs folder gone",
      async () => !(await exists(quietRow)),
    );
  } finally {
    rmSync(backupHostFile, { force: true });
    rmSync(renamedHostFile, { force: true });
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
}

/**
 * Two job tabs at pre-flight at once (#121, after `jobs` and `savedJobs`:
 * the device's key is trusted, the profile `jobs-login` exists): one on
 * the production host `jobs-r1`, planned first, one on a lab host of a
 * folder of its own, planned last. Each Start runs its own tab's plan (the
 * production one still asks first), the shell refuses to start the
 * production plan without the confirmation, and a plan that started cannot
 * start again.
 */
export async function twoPreflights({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const folder = join(workspace, "TwoJobs");
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  const prodHost = "Jobs/jobs-r1.yaml";
  const labHost = "TwoJobs/two-lab.yaml";
  /** The tab id and plan id of the job tab shown. */
  const shown = () =>
    evaluate(`(() => {
      const view = document.querySelector(${json(dialog)});
      return view ? { tab: view.closest(".slot").dataset.tab, plan: view.dataset.plan ?? null } : null;
    })()`);
  /** Brings the tab `tab` to the front by its header. */
  const showTab = async (tab) => {
    await clickOn(`[data-tab-bar] [data-tab="${tab}"]`);
    await until(`the job tab ${tab} in front`, async () => {
      const now = await shown();
      return now?.tab === tab;
    });
  };
  /** Opens a folder's run-snippet tab and plans `snippet` to pre-flight. */
  const plan = async (path, snippet) => {
    await showSideView(evaluate, "hosts");
    await clickOn(`nav button[data-item=folder][data-path=${json(path)}]`);
    await showDetails(evaluate);
    await until(`the ${path} folder's side panel`, () =>
      exists(".side [data-folder-run-snippet]"),
    );
    const before = (await shown())?.tab ?? null;
    await clickOn(".side [data-folder-run-snippet]");
    await until(`a new run-snippet tab for ${path}`, async () => {
      const now = await shown();
      return (
        now !== null &&
        now.tab !== before &&
        (await exists(`${dialog}[data-step=snippet]`))
      );
    });
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = ${json(snippet)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await clickOn(`${dialog} [data-job=plan]`);
    await until(`the pre-flight of ${snippet}`, () =>
      exists(`${dialog}[data-step=preflight][data-plan]`),
    );
    return shown();
  };
  /** What the shell answers a start of `plan` sent straight to it. */
  const startDirectly = async (plan, confirmedProduction) => {
    await evaluate(`(() => {
      window.__smokeStart = null;
      window.__TAURI_INTERNALS__
        .invoke("job_start", ${json({ plan: Number(plan), confirmedProduction, parallel: 1, label: "smoke" })})
        .then((value) => (window.__smokeStart = { value }), (error) => (window.__smokeStart = { error: String(error) }));
    })()`);
    return until("the shell's answer to the start", () =>
      evaluate("window.__smokeStart"),
    );
  };
  const result = async (host) => {
    await until("the job finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    return evaluate(`(() => {
      const rows = [...document.querySelectorAll("${dialog} [data-job-result]")];
      const row = rows.find((r) => r.dataset.jobResult === ${json(host)});
      return {
        hosts: rows.map((r) => r.dataset.jobResult),
        state: row?.dataset.hostState ?? null,
        output: row?.querySelector("[data-job-output]")?.textContent ?? "",
      };
    })()`);
  };

  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    `platform: frr\ncredential_profile: jobs-login\nport: ${DEVICE_PORT}\n`,
  );
  writeFileSync(
    join(folder, "two-lab.yaml"),
    "address: 127.0.0.1\nenvironment: lab\n",
  );
  writeFileSync(
    snippetsFile,
    `${savedSnippets ?? ""}Two prod: echo prod-plan\nTwo lab: echo lab-plan\n`,
  );
  try {
    await until("the TwoJobs folder in the tree", () =>
      exists('nav button[data-item=folder][data-path="TwoJobs"]'),
    );
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the TwoJobs hosts");
    await showSideView(evaluate, "snippets");
    await until("the two snippets loaded", () =>
      exists('[data-snippet="Two lab"]'),
    );

    // The production tab plans first, the lab tab last.
    const prod = await plan("Jobs", "Two prod");
    if (!(await exists(`${dialog} [data-job-production]`))) {
      fail("the production pre-flight did not ask about jobs-r1");
    }
    const lab = await plan("TwoJobs", "Two lab");
    if (await exists(`${dialog} [data-job-production]`)) {
      fail("the lab pre-flight asked about production");
    }
    if (prod.plan === lab.plan) fail(`one plan id for both tabs: ${prod.plan}`);
    await screenshot("two-preflights");

    // Back in the production tab: it still asks, and the shell refuses a
    // start of its plan that does not say production was confirmed.
    await showTab(prod.tab);
    const startDisabled = await evaluate(
      `document.querySelector("${dialog} [data-job=start]").disabled`,
    );
    if (!startDisabled) fail("the production tab's Start did not wait");
    const unconfirmed = await startDirectly(prod.plan, []);
    if (!unconfirmed.error?.includes("jobs-r1 was not confirmed")) {
      fail(`the shell's answer to an unconfirmed start: ${json(unconfirmed)}`);
    }
    // Confirming the lab tab's (no) production confirms nothing here.
    const labConfirmation = await startDirectly(prod.plan, [labHost]);
    if (!labConfirmation.error?.includes("not confirmed")) {
      fail(`another plan's confirmation counted: ${json(labConfirmation)}`);
    }
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until(
      "the production tab's Start enabled",
      async () =>
        !(await evaluate(
          `document.querySelector("${dialog} [data-job=start]").disabled`,
        )),
    );
    await clickOn(`${dialog} [data-job=start]`);
    const ranProd = await result(prodHost);
    if (
      json(ranProd.hosts) !== json([prodHost]) ||
      ranProd.state !== "done" ||
      !ranProd.output.includes("lab-r1# echo prod-plan")
    ) {
      fail(`the production tab ran: ${json(ranProd)}`);
    }
    step(
      "with two job tabs at pre-flight, Start in the one planned first ran its own plan, after its production question",
    );

    // The lab tab runs its own plan too.
    await showTab(lab.tab);
    await clickOn(`${dialog} [data-job=start]`);
    const ranLab = await result(labHost);
    if (
      json(ranLab.hosts) !== json([labHost]) ||
      ranLab.state !== "done" ||
      !ranLab.output.includes("lab-r1# echo lab-plan")
    ) {
      fail(`the lab tab ran: ${json(ranLab)}`);
    }
    // A plan that started is used up.
    const again = await startDirectly(prod.plan, [prodHost]);
    if (!again.error?.includes("plan the job again")) {
      fail(`a started plan started again: ${json(again)}`);
    }
    step(
      "the other tab ran its own plan, and the shell refuses an unconfirmed production plan and a plan already started",
    );
    await clickOn(`${dialog} [data-job=close]`);
    await showTab(prod.tab);
    await clickOn(`${dialog} [data-job=close]`);
    await until("both job tabs closed", async () => !(await exists(dialog)));

    // A folder file a git merge left its marks in (#514): the host, no
    // longer marked lab itself, counts as production, and pre-flight names
    // the file and the host.
    writeFileSync(
      join(folder, "two-lab.yaml"),
      `address: 127.0.0.1\nplatform: frr\ncredential_profile: jobs-login\nport: ${DEVICE_PORT}\n`,
    );
    writeFileSync(
      join(folder, "_folder.yaml"),
      "<<<<<<< HEAD\nenvironment: lab\n=======\nenvironment: staging\n>>>>>>> theirs\n",
    );
    await until("the broken folder file and its host read", async () => {
      const view = await invokeShell(evaluate, "workspace_current");
      return (
        view.problems.some((each) => each.file === "TwoJobs/_folder.yaml") &&
        view.host_safety[labHost]?.environment === "production"
      );
    });
    await plan("TwoJobs", "Two lab");
    const folderProblem = await evaluate(
      `document.querySelector('${dialog} [data-job-folder-problem="TwoJobs/_folder.yaml"]')?.textContent ?? ""`,
    );
    if (!folderProblem.includes("two-lab")) {
      fail(`pre-flight says of the broken folder: ${json(folderProblem)}`);
    }
    if (!(await exists(`${dialog} [data-job-production]`))) {
      fail("the host below the broken folder file was not asked about");
    }
    await screenshot("folder-problem-preflight");
    step(
      "a folder file with merge marks makes its host production, and pre-flight names both",
    );
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));

    // A jump host that cannot be read (#620): the host is not offered to
    // connect to, around it. A misspelt key is named as a problem.
    writeFileSync(
      join(folder, "_folder.yaml"),
      "jump_host: [jobs-r1.yaml]\nenviroment: lab\n",
    );
    await until("the unreadable jump host and the misspelt key", async () => {
      const view = await invokeShell(evaluate, "workspace_current");
      const said = view.problems
        .filter((each) => each.file === "TwoJobs/_folder.yaml")
        .map((each) => each.message);
      return (
        said.some((message) => message.includes("`jump_host`")) &&
        said.some((message) => message.includes("if `environment` was meant"))
      );
    });
    await showSideView(evaluate, "hosts");
    await expandFolder(
      evaluate,
      'nav button[data-item=folder][data-path="TwoJobs"]',
    );
    await until("the lab host's row", () =>
      exists(`nav [data-host="${labHost}"]`),
    );
    await clickOn(`nav [data-host="${labHost}"]`);
    await showDetails(evaluate);
    await until("the jump host said to be unreadable", () =>
      exists('.side [data-details-unreadable="jump host"]'),
    );
    if (
      !(await evaluate(
        `document.querySelector(".side [data-connect=default]").disabled`,
      ))
    ) {
      fail("a host whose jump host cannot be read can be connected to");
    }
    await screenshot("unreadable-jump-host");
    step(
      "a host whose jump host cannot be read is not connected to, and a misspelt key is named",
    );
  } finally {
    rmSync(folder, { recursive: true, force: true });
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
}

/**
 * Saved jobs (after `jobs`, which leaves the Jobs folder with jobs-r1
 * trusted and its profile): saved from pre-flight, run in one click from
 * the panel, saved from a past run, renamed and deleted; an entry whose
 * filter is gone says so instead of running, and a bad one is a problem.
 */
export async function savedJobs({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const view = RUN_TAB;
  const jobsFile = join(workspace, "_jobs.yaml");
  const jobsText = () =>
    existsSync(jobsFile) ? readFileSync(jobsFile, "utf8") : "";
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  const savedJob = (name) => `[data-saved-job=${json(name)}]`;
  const dialogButton = (label) =>
    `[...document.querySelectorAll("[role=dialog] button")].find((b) => b.textContent.trim() === ${json(label)})`;

  if (existsSync(jobsFile)) fail("the workspace already has a jobs file");
  writeFileSync(
    snippetsFile,
    `${savedSnippets ?? ""}Saved check: show hostname\nSaved secret: "echo vlan {{vlan}} {{enable_password}}"\n`,
  );
  try {
    // The saved jobs are in the Jobs side view, the snippets in theirs.
    await showSideView(evaluate, "jobs");
    await until("the saved jobs panel, empty", () =>
      exists("[data-saved-jobs] .hint"),
    );
    await showSideView(evaluate, "snippets");
    await until("the snippet for saved jobs", () =>
      exists('[data-snippet="Saved check"]'),
    );
    await showSideView(evaluate, "hosts");

    // Saved from pre-flight: a snippet on the Jobs folder.
    await clickOn('nav button[data-item=folder][data-path="Jobs"]');
    await showDetails(evaluate);
    await until("the Jobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the run-snippet tab", () => atStep("snippet"));
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = "Saved check";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the pre-flight list", () => atStep("preflight"));
    await clickOn(`${dialog} [data-save-job=open]`);
    await until("the save-as-job form", () =>
      exists(`${dialog} [data-save-job-form]`),
    );
    const offered = await evaluate(
      `document.querySelector("${dialog} [name=save-job-name]").value`,
    );
    if (offered !== "Saved check on Jobs") {
      fail(`the name offered is ${json(offered)}`);
    }
    await fillForm(
      { "save-job-name": "Jobs check" },
      `${dialog} [data-save-job-form]`,
    );
    await until("the job saved", () =>
      exists(`${dialog} [data-save-job-saved="Jobs check"]`),
    );
    if (
      jobsText() !== "Jobs check:\n  snippet: Saved check\n  folder: Jobs\n"
    ) {
      fail(`the jobs file holds ${json(jobsText())}`);
    }
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    step("a job was saved from its pre-flight list into the workspace");

    await schedules({ evaluate, screenshot, step });

    // A variable whose name looks like a secret (#126): the save form says
    // it is asked at each run, the file keeps only the other answer, and
    // the saved job asks it again.
    await clickOn('nav button[data-item=folder][data-path="Jobs"]');
    await showDetails(evaluate);
    await until("the Jobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the run-snippet tab", () => atStep("snippet"));
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = "Saved secret";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until("the secret snippet's text shown", async () =>
      (await text(`${dialog} [data-job-snippet-text]`)).includes(
        "{{enable_password}}",
      ),
    );
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the variables step", () => atStep("variables"));
    const variables = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-variable]")].map((i) => [i.name, i.dataset.variable])`,
    );
    const typed = { vlan: "42", enable_password: "smoke-never-kept" };
    if (
      json(variables.map(([, v]) => v).sort()) !==
      json(["enable_password", "vlan"])
    ) {
      fail(`the secret snippet asked ${json(variables)}`);
    }
    await fillForm(
      Object.fromEntries(variables.map(([input, v]) => [input, typed[v]])),
      `${dialog} form`,
    );
    await until("the pre-flight list", () => atStep("preflight"));
    await clickOn(`${dialog} [data-save-job=open]`);
    await until("the save-as-job form", () =>
      exists(`${dialog} [data-save-job-form]`),
    );
    const asked = await evaluate(
      `document.querySelector("${dialog} [data-save-job-asked]")?.dataset.saveJobAsked ?? null`,
    );
    if (asked !== "enable_password") {
      fail(
        `the save form does not say enable_password is asked: ${json(asked)}`,
      );
    }
    await fillForm(
      { "save-job-name": "Secret check" },
      `${dialog} [data-save-job-form]`,
    );
    await until("the secret job saved", () =>
      exists(`${dialog} [data-save-job-saved="Secret check"]`),
    );
    if (
      !jobsText().includes(
        "Secret check:\n  snippet: Saved secret\n  answers:\n    vlan: '42'\n  folder: Jobs\n",
      ) ||
      jobsText().includes("enable_password") ||
      jobsText().includes(typed.enable_password)
    ) {
      fail(`the jobs file holds ${json(jobsText())}`);
    }
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    await showSideView(evaluate, "jobs");
    await until("the secret job listed", () =>
      exists(savedJob("Secret check")),
    );
    await clickOn(savedJob("Secret check"));
    await until("the secret job asks its variable", () => atStep("variables"));
    const askedAgain = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-variable]")].map((i) => i.dataset.variable)`,
    );
    if (json(askedAgain) !== json(["enable_password"])) {
      fail(`the saved secret job asks ${json(askedAgain)}`);
    }
    await closeTabOf(evaluate, dialog);
    await showSideView(evaluate, "hosts");
    step(
      "a secret-looking variable's answer was not saved: the form said so and the saved job asks it at each run",
    );

    // The job's own settings are saved with it and come back (#157).
    await clickOn('nav button[data-item=folder][data-path="Jobs"]');
    await showDetails(evaluate);
    await until("the Jobs folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the run-snippet tab", () => atStep("snippet"));
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = "Saved check";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    // The times and hosts at once are set on the pre-flight list, and a
    // change plans again.
    const setInput = async (name, value) => {
      const input = `${dialog} [name=${name}]`;
      await until(`the ${name} input`, () => exists(input));
      await evaluate(`(() => {
        const input = document.querySelector(${json(input)});
        input.value = ${json(String(value))};
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
    };
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the pre-flight list", () => atStep("preflight"));
    await setInput("job-quiet-timeout", 45);
    await setInput("job-parallel", 5);
    await until("the replanned pre-flight", async () =>
      (
        await evaluate(
          `document.querySelector("${dialog} [data-job-host]")?.textContent ?? ""`,
        )
      ).includes("Quiet time 45 s"),
    );
    await clickOn(`${dialog} [data-save-job=open]`);
    await until("the save-as-job form", () =>
      exists(`${dialog} [data-save-job-form]`),
    );
    await fillForm(
      { "save-job-name": "Timed check" },
      `${dialog} [data-save-job-form]`,
    );
    await until("the timed job saved", () =>
      exists(`${dialog} [data-save-job-saved="Timed check"]`),
    );
    if (
      !jobsText().includes("Timed check:") ||
      !jobsText().includes("quiet_timeout: 45") ||
      !jobsText().includes("parallel: 5")
    ) {
      fail(`the jobs file holds ${json(jobsText())}`);
    }
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    await showSideView(evaluate, "jobs");
    await until("the timed job listed", () => exists(savedJob("Timed check")));
    await clickOn(savedJob("Timed check"));
    await until("the timed job's pre-flight", () => atStep("preflight"));
    const kept = await evaluate(
      `[document.querySelector("${dialog} [name=job-quiet-timeout]")?.value, document.querySelector("${dialog} [name=job-parallel]")?.value]`,
    );
    if (json(kept) !== json(["45", "5"])) {
      fail(`the saved job reopened with ${json(kept)}`);
    }
    await closeTabOf(evaluate, dialog);
    await showSideView(evaluate, "hosts");
    step(
      "a job's own quiet time and hosts at once were saved with it and came back when it was reopened (#157)",
    );

    // One click in the panel: pre-flight first, then it runs.
    await showSideView(evaluate, "jobs");
    await until("the saved job listed", () => exists(savedJob("Jobs check")));
    await clickOn(savedJob("Jobs check"));
    await until("the saved job's pre-flight", () => atStep("preflight"));
    const runs = await evaluate(
      `[...document.querySelectorAll("${dialog} [data-job-host]")].map((r) => r.dataset.jobHost)`,
    );
    if (json(runs) !== json(["Jobs/jobs-r1.yaml"])) {
      fail(`the saved job would run on ${json(runs)}`);
    }
    if (!(await exists(`${dialog} [data-job-production]`))) {
      fail("the saved job did not ask about the production host");
    }
    await screenshot("saved-job-preflight");
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until(
      "the start button enabled",
      async () =>
        !(await evaluate(
          `document.querySelector("${dialog} [data-job=start]").disabled`,
        )),
    );
    await clickOn(`${dialog} [data-job=start]`);
    await until("the saved job finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    const result = await evaluate(`(() => {
      const row = document.querySelector('${dialog} [data-job-result="Jobs/jobs-r1.yaml"]');
      return { state: row.dataset.hostState, output: row.querySelector("[data-job-output]").textContent };
    })()`);
    if (
      result.state !== "done" ||
      !result.output.includes("lab-r1# show hostname")
    ) {
      fail(`the saved job's result: ${json(result)}`);
    }
    step("a saved job started from the panel showed pre-flight, then ran");

    // Saved from the past run, in its tab.
    await clickOn(`${dialog} [data-job=view]`);
    await until("the run in its tab", () =>
      exists(`${view} [data-run-details] [data-save-job=open]`),
    );
    // It says which saved job it was (#602).
    if (!(await exists(`${view} [data-run-saved-job="Jobs check"]`))) {
      fail("the saved job's run does not name the job");
    }
    await clickOn(`${view} [data-save-job=open]`);
    await until("the run tab's save form", () =>
      exists(`${view} [data-save-job-form]`),
    );
    await fillForm(
      { "save-job-name": "From a run" },
      `${view} [data-save-job-form]`,
    );
    await until("the run saved as a job", () =>
      exists(`${view} [data-save-job-saved="From a run"]`),
    );
    await closeTabOf(evaluate, ".slot[data-view-slot=run]");
    await until("the job saved from a run listed", () =>
      exists(savedJob("From a run")),
    );
    if (
      !jobsText().includes(
        "From a run:\n  snippet: Saved check\n  folder: Jobs\n",
      )
    ) {
      fail(`the jobs file holds ${json(jobsText())}`);
    }
    step("a past run was saved as a job from its tab");

    // Renamed and deleted from the panel.
    await clickOn('[data-saved-job-rename="From a run"]');
    await until("the rename dialog", () =>
      exists("[role=dialog] form [name=name]"),
    );
    await fillForm({ name: "Renamed job" }, "[role=dialog] form");
    await until("the renamed job", () => exists(savedJob("Renamed job")));
    if (
      !jobsText().includes("Renamed job:") ||
      jobsText().includes("From a run:")
    ) {
      fail(`the jobs file after the rename: ${json(jobsText())}`);
    }
    await clickOn('[data-saved-job-delete="Renamed job"]');
    await until("the delete confirmation", () =>
      evaluate(`!!${dialogButton("Delete")}`),
    );
    await mouseClickElement(evaluate, dialogButton("Delete"), "Delete");
    await until(
      "the deleted job gone",
      async () => !(await exists(savedJob("Renamed job"))),
    );
    if (jobsText().includes("Renamed job:")) fail("the deleted job is on disk");
    step("a saved job was renamed and deleted from the panel");

    // Edited outside the app: picked up; a gone filter says so, a bad
    // entry is a problem.
    writeFileSync(
      jobsFile,
      `${jobsText()}Gone filter:\n  snippet: Saved check\n  filter: Nowhere\nBroken job: {}\nOld secret:\n  snippet: Saved secret\n  answers:\n    vlan: '7'\n    enable_password: smoke-old-answer\n  folder: Jobs\n`,
    );
    await until("the edited jobs file picked up", () =>
      exists('[data-saved-job-problem="Gone filter"]'),
    );
    // An answer that looks like a secret, already in the file (#126): the
    // job says it is no longer used, never shows it, and the file is left
    // as it was.
    await until("the ignored answer named", () =>
      exists('[data-saved-job-ignored="enable_password"]'),
    );
    const ignored = await text('[data-saved-job-ignored="enable_password"]');
    if (
      !ignored.includes("no longer used") ||
      !ignored.includes("cannot remove it from the git history")
    ) {
      fail(`the ignored answer's notice reads ${json(ignored)}`);
    }
    if ((await text("[data-saved-jobs]")).includes("smoke-old-answer")) {
      fail("the ignored answer is shown");
    }
    if (!jobsText().includes("enable_password: smoke-old-answer")) {
      fail("the jobs file was rewritten");
    }
    step(
      "an answer that looks like a secret in the jobs file is named as no longer used, and left in the file",
    );
    if (
      !(await text('[data-saved-job-problem="Gone filter"]')).includes(
        "Nowhere",
      )
    ) {
      fail("the gone filter's job does not name the filter");
    }
    if (await exists(savedJob("Broken job"))) fail("a bad entry was listed");
    // The problem is at the foot of the Hosts view (and marks its icon).
    await until("the Hosts icon marked", () =>
      exists("[data-rail=hosts][data-problems]"),
    );
    await showSideView(evaluate, "hosts");
    await clickOn("[data-problems]");
    await until("the bad entry listed as a problem", async () =>
      (await text("[data-problems-list]")).includes("saved job `Broken job`"),
    );
    await showSideView(evaluate, "jobs");
    await clickOn(savedJob("Gone filter"));
    await until("the refusal", async () =>
      (await text("[data-saved-jobs-error]")).includes(
        "there is no saved filter called Nowhere",
      ),
    );
    if (await exists(dialog)) fail("a saved job whose filter is gone opened");
    await screenshot("saved-jobs");
    step(
      "an external edit was picked up: a job whose filter is gone says so, a bad entry is a problem",
    );
  } finally {
    rmSync(jobsFile, { force: true });
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
  await until(
    "the saved jobs gone",
    async () => !(await exists("[data-saved-job]")),
  );
  await showSideView(evaluate, "hosts");
}

/**
 * A schedule of the saved job "Jobs check" (#329, inside `savedJobs`): set
 * from the Jobs view after its plan is shown, listed with when it is next
 * due, then removed. A smoke run writes the task to
 * `smoke-scheduled-tasks` in the data folder, never to Task Scheduler.
 */
export async function schedules({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const panel = "[data-jobs-view] [data-schedules]";
  const tasks = join(appData, "smoke-scheduled-tasks");
  const taskFiles = () => (existsSync(tasks) ? readdirSync(tasks) : []);

  await showSideView(evaluate, "jobs");
  await until("the schedules panel", () =>
    exists(`${panel} [data-schedule-new]`),
  );
  if (await exists(`${panel} [data-schedules-refused]`)) {
    fail("a smoke run cannot set schedules");
  }
  await clickOn(`${panel} [data-schedule-new]`);
  await until("the schedule form", () =>
    exists(`${panel} [data-schedule-form]`),
  );
  // Typed in, not submitted: submitting would review the plan first.
  await evaluate(`(() => {
    const input = document.querySelector(${json(`${panel} [data-schedule-name]`)});
    input.value = "Smoke nightly";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const select = document.querySelector(${json(`${panel} [data-schedule-what]`)});
    select.value = "job:Jobs check";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await clickOn(`${panel} [data-schedule-review]`);
  await until(
    "the schedule's plan",
    async () =>
      (await exists(`${panel} [data-schedule-plan]`)) ||
      (await exists(`${panel} [data-schedule-error]`)),
  );
  if (await exists(`${panel} [data-schedule-error]`)) {
    fail(
      `the schedule's plan: ${await evaluate(`document.querySelector(${json(`${panel} [data-schedule-error]`)}).textContent`)}`,
    );
  }
  // The Jobs folder's jobs-r1 is a production host: left out until the
  // schedule says yes to production hosts, which needs the plan shown again.
  if (await exists(`${panel} [data-schedule-plan-production]`)) {
    await clickOn(`${panel} [data-schedule-production]`);
    await until(
      "the plan to show again",
      async () => !(await exists(`${panel} [data-schedule-plan]`)),
    );
    await clickOn(`${panel} [data-schedule-review]`);
    await until(
      "the schedule's plan with production hosts",
      async () =>
        (await exists(`${panel} [data-schedule-plan-production-runs]`)) ||
        (await exists(`${panel} [data-schedule-error]`)),
    );
    step(
      "a schedule runs production hosts only once told to, after a new plan",
    );
  }
  const hosts = Number(
    await evaluate(
      `document.querySelector(${json(`${panel} [data-schedule-plan]`)}).getAttribute("data-schedule-plan")`,
    ),
  );
  if (!(hosts > 0)) fail(`the schedule's plan runs on ${hosts} hosts`);
  await screenshot("schedule-plan");
  await clickOn(`${panel} [data-schedule-save]`);
  await until("the schedule listed", () => exists(`${panel} [data-schedule]`));
  const id = await evaluate(
    `document.querySelector(${json(`${panel} [data-schedule]`)}).getAttribute("data-schedule")`,
  );
  const next = await evaluate(
    `document.querySelector(${json(`${panel} [data-schedule-next]`)}).getAttribute("data-schedule-next")`,
  );
  if (!/ 02:00$/.test(next)) fail(`the schedule is next due ${json(next)}`);
  // Set here, it runs this folder (a copy's would say so, #329).
  if (
    !(await exists(
      `${panel} [data-schedule="${id}"][data-schedule-folder="here"]`,
    ))
  ) {
    fail("the schedule set here is not listed as running this folder");
  }
  if (!taskFiles().some((name) => name.startsWith(id))) {
    fail(`no task was written for the schedule ${id}: ${json(taskFiles())}`);
  }
  const task = readFileSync(
    join(
      tasks,
      taskFiles().find((name) => name.startsWith(id)),
    ),
    "utf8",
  );
  if (!task.includes("--run-schedule") && !task.includes("--scheduled=")) {
    fail("the task written does not start a scheduled run");
  }
  step("a schedule was set from the Jobs view after its plan was shown");

  await evaluate(
    `document.querySelector(${json(`${panel} [data-schedule-remove="${id}"]`)}).click()`,
  );
  await until("the schedule's removal asked", () =>
    exists(`${panel} [data-schedule-confirm-remove="${id}"]`),
  );
  await clickOn(`${panel} [data-schedule-confirm-remove="${id}"]`);
  await until(
    "the schedule gone",
    async () => !(await exists(`${panel} [data-schedule]`)),
  );
  if (taskFiles().some((name) => name.startsWith(id))) {
    fail("the schedule's task stayed after it was removed");
  }
  step("removing the schedule removed its task");
  await showSideView(evaluate, "hosts");
}

/**
 * The neighbour list (#684): a search shows its commands before it starts
 * and changes no file; the list names what is on the host's port; the
 * neighbour becomes a host only once it is chosen, with the file it gets
 * shown first. The refresh is off as the app starts.
 */
export async function neighbours({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const view = ".slot.view:not([hidden]) [data-view=neighbours]";
  const folder = join(workspace, "Neighbours");
  const added = join(folder, "lab-leaf1.yaml");
  const row = `${view} [data-neighbour][data-host="Neighbours/nb-r1.yaml"][data-port=Gi1]`;

  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    "platform: ios\ncredential_profile: jobs-login\nenvironment: lab\n",
  );
  writeFileSync(
    join(folder, "nb-r1.yaml"),
    `address: 127.0.0.1\nport: ${DEVICE_PORT}\n`,
  );
  try {
    await until("the Neighbours folder in the tree", () =>
      exists('nav button[data-item=folder][data-path="Neighbours"]'),
    );
    // Written on disk, so its stored login waits for a yes (#343).
    await sendWaitingLogins(evaluate, "the Neighbours hosts");
    const { neighbourRefreshHours } = await invokeShell(
      evaluate,
      "preferences_get",
    );
    if (neighbourRefreshHours !== 0)
      fail(`the neighbour list refreshes itself: ${neighbourRefreshHours}`);

    await showSideView(evaluate, "hosts");
    await clickOn('nav button[data-item=folder][data-path="Neighbours"]');
    await showDetails(evaluate);
    await folderAction(evaluate, "neighbours");
    await until("the pre-flight of the search", () =>
      exists(`${JOB_TAB}[data-step=preflight][data-plan]`),
    );
    await clickOn(`${JOB_TAB} [data-job-lines-toggle="Neighbours/nb-r1.yaml"]`);
    const sent = await until("the lines of the search", () =>
      evaluate(
        `document.querySelector(${json(`${JOB_TAB} [data-job-lines-text]`)})?.textContent ?? null`,
      ),
    );
    for (const command of [
      "show lldp neighbors detail",
      "show cdp neighbors detail",
    ]) {
      if (!sent.includes(command)) fail(`the search sends: ${json(sent)}`);
    }
    await clickOn(`${JOB_TAB} [data-job=start]`);
    await until("the search finished", () =>
      exists(`${JOB_TAB} [data-job-progress][data-finished]`),
    );
    if (!(await exists(`${JOB_TAB} [data-job-neighbours="1"]`)))
      fail("the search did not say that it found one neighbour");
    if (existsSync(added)) fail("the search itself added a host");
    await clickOn(`${JOB_TAB} [data-job=neighbours]`);
    await until("the neighbour in the list", () =>
      exists(`${row}[data-standing=missing]`),
    );
    await screenshot("neighbours");
    step(
      "a search showed its commands first, listed the neighbour on Gi1 as missing and changed no file; the refresh is off",
    );

    await clickOn(`${row} [data-neighbour-tick]`);
    await clickOn(`${view} [data-neighbours=choose]`);
    await until("the form to add it", () => exists(`${view}[data-step=add]`));
    const closing = "[data-confirm-close][data-confirm-unsaved]";
    await clickOn("[data-tab-view=neighbours] [data-tab-close]");
    await until("the question about the form", () => exists(closing));
    await clickOn(`${closing} [data-confirm=cancel]`);
    await until("the question gone", async () => !(await exists(closing)));
    if (!(await exists(`${view}[data-step=add]`)))
      fail("Cancel did not keep the form");
    await evaluate(`(() => {
      const select = document.querySelector(${json(`${view} [name=neighbours-folder]`)});
      select.value = "Neighbours";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until("the file it gets", () =>
      evaluate(
        `document.querySelector(${json(`${view} [data-neighbour-file]`)})?.textContent === "Neighbours/lab-leaf1.yaml"`,
      ),
    );
    if (!(await exists(`${view} [data-neighbours-profile="jobs-login"]`)))
      fail("the form does not name the login the host takes");
    await screenshot("neighbours-add");
    if (existsSync(added)) fail("the host was written before Add");
    await clickOn(`${view} [data-neighbours=add]`);
    await until("the neighbour known as a host", () =>
      exists(`${row}[data-standing=known]`),
    );
    const written = readFileSync(added, "utf8");
    if (!written.includes("192.0.2.41") || !written.includes("eos"))
      fail(`the added host's file: ${json(written)}`);
    step(
      "the chosen neighbour was added as a host only after its file and login were shown, and the list knows it",
    );

    await clickOn(`${view} [data-neighbours=clear]`);
    await clickOn(`${view} [data-neighbours=clear-yes]`);
    await until("the list empty", () =>
      exists(`${view} [data-neighbours-empty]`),
    );
    if (!existsSync(added)) fail("clearing the list removed a host");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
  await closeTabOf(evaluate, view);
  await until(
    "the Neighbours folder gone",
    async () =>
      !(await exists('nav button[data-item=folder][data-path="Neighbours"]')),
  );
  await showSideView(evaluate, "hosts");
}
