// Areas of the end-to-end smoke test (scripts/smoke.mjs). The vault, and a computer without a keychain.

import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  APP_FOLDER,
  CREDENTIALS,
  CTRL,
  JOBS_SIDE,
  PASSWORD,
  PREFERENCES,
  RUN_TAB,
  SHOWN_SESSION,
  SSH_PORT,
  USERNAME,
  appData,
  browserEnded,
  checkContrast,
  checkOwnFrame,
  clickButton,
  closePreferences,
  closeTabOf,
  connectDevTools,
  connectWindow,
  evaluateIn,
  fail,
  invokeShell,
  mouseClick,
  narrowFrame,
  newProfile,
  openPreferences,
  openProfiles,
  openRoot,
  openRun,
  paletteChoose,
  pressKey,
  reachableElement,
  restartApp,
  screenOf,
  sendWaitingLogins,
  showSideView,
  startApp,
  still,
  until,
  workspace,
} from "./helpers.mjs";

/** The headless binary asks the running app for `host`'s credentials
 * (#49), as a script would, with no console to ask a master password on
 * (`windowsHide`). */
function headlessCredentials(host) {
  return spawnSync(
    join(APP_FOLDER, "enodix-cli.exe"),
    ["credentials", workspace, host],
    {
      encoding: "utf8",
      windowsHide: true,
      env: { ...process.env, ENODIX_DATA_DIR: appData },
      timeout: 30_000,
    },
  );
}

/** The same, started without waiting (#95: outside a job, the app asks
 * the user before it answers); resolves to what `spawnSync` gives. */
function headlessCredentialsLater(host) {
  return new Promise((resolve) => {
    const child = spawn(
      join(APP_FOLDER, "enodix-cli.exe"),
      ["credentials", workspace, host],
      {
        windowsHide: true,
        env: { ...process.env, ENODIX_DATA_DIR: appData },
      },
    );
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    const timer = setTimeout(() => child.kill(), 90_000);
    child.on("error", (error) => {
      clearTimeout(timer);
      resolve({ status: null, stdout, stderr, error });
    });
    child.on("close", (status) => {
      clearTimeout(timer);
      resolve({ status, stdout, stderr });
    });
  });
}

/**
 * The bottom notices (#98) at each of `widths`: the window is set that
 * wide, and then no two notices in their column overlap, and a mouse at
 * every button of theirs reaches that button (nothing drawn over it). The
 * window gets its size back. `need`: the notices that must be up (their
 * selectors). Resolves to what was up, by marker.
 */
async function bottomNoticesClear(evaluate, where, need, widths) {
  const devtools = evaluate.devtools;
  const { windowId, bounds } = await devtools.send(
    "Browser.getWindowForTarget",
  );
  const up = new Set();
  try {
    for (const width of widths) {
      await devtools.send("Browser.setWindowBounds", {
        windowId,
        bounds: { width, height: bounds.height },
      });
      await until(
        `${where} at ${width} px`,
        async () =>
          Math.abs((await evaluate("window.innerWidth")) - width) <= 1,
      );
      await still(evaluate, "[data-bottom-notices]", `the notices ${where}`);
      const seen = await evaluate(`(() => {
        const column = document.querySelector("[data-bottom-notices]");
        if (!column) return null;
        const notices = [...column.children].filter(
          (each) => each.getBoundingClientRect().height > 0,
        );
        const marker = (each) =>
          [...each.attributes].find((a) => a.name.startsWith("data-"))?.name ??
          each.tagName;
        const overlaps = [];
        notices.forEach((one, i) =>
          notices.slice(i + 1).forEach((other) => {
            const a = one.getBoundingClientRect();
            const b = other.getBoundingClientRect();
            if (a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom)
              overlaps.push(marker(one) + " and " + marker(other));
          }),
        );
        return {
          markers: notices.map(marker),
          overlaps,
          buttons: column.querySelectorAll("button").length,
        };
      })()`);
      if (!seen) fail(`${where}: no bottom notices at ${width} px`);
      for (const selector of need) {
        if (
          !(await evaluate(
            `!!document.querySelector("[data-bottom-notices] " + ${JSON.stringify(selector)})`,
          ))
        )
          fail(`${where}: ${selector} is not among the bottom notices`);
      }
      if (seen.overlaps.length)
        fail(`${where} at ${width} px: ${seen.overlaps.join(", ")} overlap`);
      for (let index = 0; index < seen.buttons; index++) {
        await reachableElement(
          evaluate,
          `document.querySelectorAll("[data-bottom-notices] button")[${index}]`,
          `button ${index + 1} of the bottom notices at ${width} px`,
        );
      }
      seen.markers.forEach((marker) => up.add(marker));
    }
  } finally {
    await devtools.send("Browser.setWindowBounds", {
      windowId,
      bounds: { width: bounds.width, height: bounds.height },
    });
  }
  await until(
    `${where} as wide as before`,
    async () =>
      Math.abs((await evaluate("window.innerWidth")) - bounds.width) <= 1,
  );
  return [...up];
}

const MASTER_PASSWORD = "smoke master passw0rd";

/**
 * The vault: a profile is created, the vault turned on in Preferences
 * (the password twice, the no-recovery warning), the app restarted. The
 * unlock screen comes before the workspace, refuses a wrong password, then
 * unlocks, and the profile (now only in the vault: the smoke's keychain is
 * in memory and gone with the restart) logs in. Resolves to the last page.
 */
export async function vault({ app, devtools, evaluate, step }) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const click = (label) => clickButton(evaluate, label);
  const fillForm = (fields, form) =>
    evaluate(`(() => {
      const fields = ${JSON.stringify(fields)};
      const form = document.querySelector(${JSON.stringify(form)});
      for (const [name, value] of Object.entries(fields)) {
        const input = form.querySelector("[name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
      form.requestSubmit();
    })()`);
  const vaultFile = join(appData, "credentials.vault");
  const hostRow = 'nav [data-host="vault-r1.yaml"]';
  const profilesDialog = CREDENTIALS;

  // A host that names a profile, and the profile.
  writeFileSync(
    join(workspace, "vault-r1.yaml"),
    `name: vault-r1\naddress: 127.0.0.1\nport: ${SSH_PORT}\ncredential_profile: vault-login\n`,
  );
  // The workspace switcher is still open from the restart checks.
  await evaluate(
    `window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))`,
  );
  await until(
    "the switcher closed",
    async () => !(await exists("[data-dialog=workspaces]")),
  );
  await until("the new host in the tree", () => exists(hostRow));
  // The Credentials view says where profiles are kept, marks the one the
  // host names as not set up here, and sets it up in place.
  await openProfiles(evaluate);
  await until("the keychain named in the Credentials view", () =>
    exists(`${profilesDialog} [data-credentials-vault=off]`),
  );
  const missingRow = `${profilesDialog} [data-profile="vault-login"][data-profile-missing]`;
  await until("the missing profile marked", () => exists(missingRow));
  await clickOn(`${missingRow} [data-profile-setup]`);
  await until(
    "the set-up form",
    async () =>
      (await exists(`${profilesDialog} [name=profile-username]`)) &&
      !(await exists(`${profilesDialog} [name=profile-name]`)),
  );
  await fillForm(
    { "profile-username": USERNAME, "profile-password": PASSWORD },
    `${profilesDialog} form`,
  );
  await until("the profile listed as set up", () =>
    exists(
      `${profilesDialog}[data-mode=list] [data-profile="vault-login"]:not([data-profile-missing])`,
    ),
  );
  step("the Credentials view marked a missing profile and set it up");
  // vault-r1 was written on disk while the workspace was open: with its
  // profile set up, its stored login waits for a yes (#343), unless the
  // workspace was first noted after the file came.
  await sendWaitingLogins(evaluate, "vault-r1");

  // Turning the vault on asks for the password twice, with the warning.
  await clickOn("[data-open-preferences]");
  await until("the keychain in use", () => exists("[data-vault-status=off]"));
  await clickOn("[data-vault=turn-on]");
  const warning = await until("the no-recovery warning", () =>
    evaluate(
      `document.querySelector("[data-vault-warning]")?.textContent ?? ""`,
    ),
  );
  if (!/forget/.test(warning) || !/recover/.test(warning)) {
    fail(`the vault warning: ${warning}`);
  }
  // This run's store is its own: there are no logins of other copies to ask
  // about (#519).
  if (await exists("[data-vault-others]")) {
    fail("the vault form asks about logins of other copies");
  }
  await evaluate(`(() => {
    const form = document.querySelector("[data-vault-form]");
    for (const [name, value] of [["vault-password", "one"], ["vault-repeat", "two"]]) {
      const input = form.querySelector("[name=" + name + "]");
      input.value = value;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
  })()`);
  await until("different passwords refused", () =>
    evaluate(
      `!!document.querySelector("[data-vault-differ]") && document.querySelector("[data-vault=confirm]").disabled`,
    ),
  );
  await fillForm(
    { "vault-password": MASTER_PASSWORD, "vault-repeat": MASTER_PASSWORD },
    "[data-vault-form]",
  );
  await until("the vault in use", () => exists("[data-vault-status=unlocked]"));
  if (!existsSync(vaultFile)) fail("turning the vault on wrote no file");
  const everyFile = readdirSync(appData, {
    recursive: true,
    withFileTypes: true,
  })
    .filter((entry) => entry.isFile())
    .map((entry) => readFileSync(join(entry.parentPath, entry.name)))
    .map((bytes) => bytes.toString("latin1"))
    .join("\n");
  for (const secret of [MASTER_PASSWORD, PASSWORD]) {
    if (everyFile.includes(secret)) fail("a secret is in the data folder");
  }
  await closePreferences(evaluate);
  await until("the vault unlocked in the Credentials view", () =>
    exists(`${profilesDialog} [data-credentials-vault=unlocked]`),
  );
  await until("the vault unlocked on the status line", () =>
    exists("[data-status-line] [data-status-vault=unlocked]"),
  );
  await showSideView(evaluate, "hosts");
  step(
    "the vault was turned on: password twice, warned, nothing plain on disk",
  );

  // After a restart, the unlock screen comes first and refuses a wrong
  // password.
  const next = await restartApp(app, devtools);
  const again = next.evaluate;
  const shown = (selector) =>
    again(`!!document.querySelector(${JSON.stringify(selector)})`);
  const unlock = (password) =>
    again(`(() => {
      const form = document.querySelector("[data-unlock-screen] form");
      const input = form.querySelector("[name=vault-unlock-password]");
      input.value = ${JSON.stringify(password)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      form.requestSubmit();
    })()`);
  await until("the unlock screen", () => shown("[data-unlock-screen]"));
  if (!(await shown("[data-unlock=quit]")))
    fail("the unlock screen has no Quit");
  // The new look: the lock mark and the app name over the form.
  if (
    !(await again(
      `!!document.querySelector("[data-unlock-screen] [data-unlock-mark] svg.lucide-icon") && document.querySelector("[data-unlock-screen] h1")?.textContent.length > 0`,
    ))
  )
    fail("the unlock screen lacks its mark and title");
  // It covers the top bar, so it has the window's buttons and a strip
  // that drags the window of its own (#80).
  if (
    (await again(
      `[...document.querySelectorAll("[data-unlock-screen] [data-window-bar][data-tauri-drag-region] [data-window-control]")].map((b) => b.getAttribute("aria-label")).join()`,
    )) !== "Minimize,Maximize,Close"
  )
    fail("the unlock screen lacks the window's buttons");
  await checkContrast(again, "unlock screen");
  const whileLocked = headlessCredentials("vault-r1.yaml");
  if (
    whileLocked.status !== 1 ||
    !whileLocked.stderr.includes("running but its vault is locked")
  ) {
    fail(
      `enodix-cli with the vault locked: ${whileLocked.status} ${whileLocked.stderr} ${whileLocked.error ?? ""}`,
    );
  }
  if (await shown("nav [data-host]")) {
    fail("the workspace opened before unlocking");
  }
  await unlock("not the master password");
  await until("the wrong password reported", () =>
    shown("[data-unlock-error=wrongPassword]"),
  );
  if (await shown("nav [data-host]")) {
    fail("a wrong password opened the workspace");
  }
  step(
    "after a restart the unlock screen came first and refused a wrong password",
  );

  // A file that cannot be the vault (#127: untested until then) is said to
  // be damaged, whatever the password; the vault is put back after.
  const sealed = readFileSync(vaultFile);
  writeFileSync(vaultFile, "this is not a vault file\n");
  try {
    await unlock(MASTER_PASSWORD);
    await until("the damaged vault reported", () =>
      shown("[data-unlock-error=damaged]"),
    );
    const said = await again(
      `document.querySelector("[data-unlock-error=damaged]")?.textContent ?? ""`,
    );
    if (!said.includes("cannot be opened with any password"))
      fail(`the damaged vault is said as ${JSON.stringify(said)}`);
    if (await shown("nav [data-host]")) {
      fail("a damaged vault opened the workspace");
    }
  } finally {
    writeFileSync(vaultFile, sealed);
  }
  step(
    "a vault file that is not a vault was said to be damaged, nothing opened",
  );

  // Unlocked, the workspace opens and the profile logs in from the vault.
  await unlock(MASTER_PASSWORD);
  await until(
    "the unlock screen gone",
    async () => !(await shown("[data-unlock-screen]")),
  );
  await until("the workspace after unlocking", () => shown(hostRow));
  await mouseClick(again, hostRow, { double: true });
  await until(
    "the Connected status",
    async () =>
      (await again(
        `document.querySelector("${SHOWN_SESSION} [role=status]")?.textContent ?? ""`,
      )) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screenOf(again, SHOWN_SESSION)).includes("test-ssh$"),
  );
  if (await shown("input[name=password]")) fail("a password was asked for");
  step("unlocked, the workspace opened and the vault's profile logged in");

  // Outside a job the binary gets nothing before the user's yes (#95):
  // the question names it by its file, and only a click answers it.
  const asking = headlessCredentialsLater("vault-r1.yaml");
  await until("the question about enodix-cli", () =>
    shown("[data-agent-question]"),
  );
  const named = await again(
    `document.querySelector("[data-agent-question-program]")?.textContent ?? ""`,
  );
  if (!named.toLowerCase().includes("enodix-cli.exe"))
    fail(`the question names ${JSON.stringify(named)}`);
  await mouseClick(again, "[data-agent-question-allow]");
  const unlocked = await asking;
  if (await shown("[data-agent-question]"))
    fail("the question stayed after it was answered");
  if (unlocked.status !== 0) {
    fail(
      `enodix-cli with the vault unlocked: ${unlocked.status} ${unlocked.stderr}`,
    );
  }
  const login = JSON.parse(unlocked.stdout);
  if (login.username !== USERNAME || login.auth.password !== PASSWORD) {
    fail(`enodix-cli got ${login.username} / ${login.auth.kind}`);
  }
  step(
    "the headless binary was refused while the vault was locked, and got the login from the unlocked app once the user allowed it",
  );

  await scheduledRunNotRun(again, step);

  await lockWhileRunning({ current: next, step });

  return vaultUpkeep({ current: next, vaultFile, hostRow, step });
}

/**
 * A scheduled run (#329) with the vault on: the headless binary started as
 * a scheduler would (`--scheduled`, no console) never asks the unlocked
 * app, runs nothing and exits 5; the Jobs side view lists the run it kept
 * as not run, and its tab names the schedule and why.
 */
async function scheduledRunNotRun(evaluate, step) {
  const result = spawnSync(
    join(APP_FOLDER, "enodix-cli.exe"),
    [
      "backup",
      workspace,
      "--folder",
      "Lab",
      "--scheduled",
      "Smoke nightly",
      "--expect-digest",
      "0".repeat(64),
      "--json",
    ],
    {
      encoding: "utf8",
      windowsHide: true,
      env: { ...process.env, ENODIX_DATA_DIR: appData },
      timeout: 30_000,
    },
  );
  if (result.status !== 5) {
    fail(
      `enodix-cli --scheduled with the vault on: ${result.status} ${result.stderr} ${result.error ?? ""}`,
    );
  }
  const summary = JSON.parse(result.stdout);
  if (!summary.run || !String(summary.not_run).includes("vault")) {
    fail(`enodix-cli --scheduled kept ${result.stdout}`);
  }
  if (await evaluate(`!!document.querySelector("[data-agent-question]")`)) {
    fail("a scheduled run asked the app for the logins");
  }
  await showSideView(evaluate, "jobs");
  const row = `${JOBS_SIDE} [data-run="${summary.run}"]`;
  await until("the scheduled run listed as not run", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(row)})?.matches("[data-run-not-run][data-run-scheduled='Smoke nightly']") ?? false`,
    ),
  );
  await openRun(evaluate, summary.run);
  const details = `${RUN_TAB} [data-run-details="${summary.run}"]`;
  if (
    !(await evaluate(
      `!!document.querySelector(${JSON.stringify(`${details} [data-run-schedule="Smoke nightly"]`)}) && (document.querySelector(${JSON.stringify(`${details} [data-run-not-run]`)})?.textContent ?? "").includes("vault")`,
    ))
  ) {
    fail("the scheduled run's tab does not say its schedule and why");
  }
  await closeTabOf(evaluate, details);
  // A saved job that is gone (#532): the run is kept too, naming it, and
  // there is nothing to run again. The Jobs side view is open meanwhile, and
  // lists the run as it comes (#602).
  await showSideView(evaluate, "jobs");
  await until("the runs listed before the next one", () =>
    evaluate(`!!document.querySelector(${JSON.stringify(row)})`),
  );
  const gone = spawnSync(
    join(APP_FOLDER, "enodix-cli.exe"),
    [
      "run",
      workspace,
      "No such job",
      "--scheduled",
      "Smoke nightly",
      "--expect-digest",
      "0".repeat(64),
      "--json",
    ],
    {
      encoding: "utf8",
      windowsHide: true,
      env: { ...process.env, ENODIX_DATA_DIR: appData },
      timeout: 30_000,
    },
  );
  const goneRun = gone.status === 5 ? JSON.parse(gone.stdout).run : null;
  if (!goneRun) {
    fail(
      `enodix-cli --scheduled for a job that is gone: ${gone.status} ${gone.stdout} ${gone.stderr} ${gone.error ?? ""}`,
    );
  }
  await until("the scheduled run of a job that is gone listed", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${JOBS_SIDE} [data-run="${goneRun}"][data-run-not-run]`)})`,
    ),
  );
  await openRun(evaluate, goneRun);
  const goneDetails = `${RUN_TAB} [data-run-details="${goneRun}"]`;
  const goneTitle = await evaluate(
    `document.querySelector(${JSON.stringify(goneDetails)})?.closest("[data-view=run]")?.querySelector("h2")?.textContent ?? ""`,
  );
  if (goneTitle !== "Saved job No such job") {
    fail(`the run of a job that is gone is called ${goneTitle}`);
  }
  if (
    await evaluate(
      `!!document.querySelector(${JSON.stringify(`${goneDetails} [data-run-action=again]`)})`,
    )
  ) {
    fail("the run of a job that is gone can be run again");
  }
  await closeTabOf(evaluate, goneDetails);
  step(
    "a scheduled run with the vault on ran nothing, asked nobody, and is listed as not run with its schedule and why, also when its saved job is gone, and as it comes in a Jobs view left open",
  );
}

/**
 * Locking the vault while the app runs (#96), on the unlocked app `current`
 * with vault-r1's session connected: the status line's Lock locks it, the
 * session stays connected and the headless binary is told "locked"; the
 * device ends the session, and Enter's reconnect asks for the master
 * password in the pane, then logs in with the vault's profile. Then the
 * palette's Lock, and the status line's Unlock asks over the window.
 */
export async function lockWhileRunning({ current, step }) {
  const { evaluate, devtools } = current;
  const shown = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const status = () =>
    evaluate(
      `document.querySelector("${SHOWN_SESSION} [role=status]")?.textContent ?? ""`,
    );
  const type = async (keys) => {
    for (const char of keys) {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await devtools.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  };
  const giveMaster = (card) =>
    evaluate(`(() => {
      const input = document.querySelector(${JSON.stringify(`${card} [name=vault-unlock-card-password]`)});
      input.value = ${JSON.stringify(MASTER_PASSWORD)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.form.requestSubmit();
    })()`);
  const vaultSays = (status) =>
    until(`the vault ${status} on the status line`, () =>
      shown(`[data-status-line] [data-status-vault=${status}]`),
    );

  await mouseClick(evaluate, "[data-status-line] [data-vault-lock]");
  await vaultSays("locked");
  if ((await status()) !== "Connected")
    fail(`locking the vault left the session ${await status()}`);
  const lockedCli = headlessCredentials("vault-r1.yaml");
  if (lockedCli.status !== 1 || !lockedCli.stderr.includes("locked")) {
    fail(
      `enodix-cli after the Lock: ${lockedCli.status} ${lockedCli.stderr} ${lockedCli.error ?? ""}`,
    );
  }
  step(
    "the status line's Lock locked the vault: the session stayed connected, the headless binary was told it is locked",
  );

  await mouseClick(evaluate, `${SHOWN_SESSION} .xterm`);
  await type("exit\r");
  await until("the closed status", async () =>
    (await status()).startsWith("Closed"),
  );
  await type("\r");
  const paneCard = `${SHOWN_SESSION} [data-vault-unlock-card]`;
  await until("the master password asked in the pane", () => shown(paneCard));
  if (!(await shown(`${paneCard}[data-app-question]`)))
    fail("the master password card is not marked as the app's question");
  await giveMaster(paneCard);
  await until(
    "the reconnected session",
    async () => (await status()) === "Connected",
  );
  await vaultSays("unlocked");
  if (await shown("[data-vault-unlock-card]"))
    fail("the master password card stayed after the unlock");
  step(
    "Enter's reconnect asked for the master password in the pane, then logged in with the vault's profile",
  );

  await pressKey(evaluate, "k", "KeyK", CTRL);
  await until("the palette", () => shown("input[name=palette-query]"));
  await paletteChoose(
    evaluate,
    "lock the vault",
    '[data-palette-command="vault-lock"]',
  );
  await vaultSays("locked");
  await mouseClick(evaluate, "[data-status-line] [data-vault-unlock]");
  const windowCard = "[data-vault-unlock-card]";
  await until("the master password asked over the window", () =>
    shown(windowCard),
  );
  await giveMaster(windowCard);
  await vaultSays("unlocked");
  step("the palette's Lock locked it, the status line's Unlock unlocked it");

  // The idle lock's minutes, in Preferences: written to the file, then
  // set back to never, so the rest of the run is not locked under it.
  const minutesField = `${PREFERENCES} [name=vault-lock-minutes]`;
  const setMinutes = (minutes) =>
    evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(minutesField)});
      field.value = ${JSON.stringify(String(minutes))};
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const preferencesSay = (line) =>
    readFileSync(join(appData, "preferences.yaml"), "utf8")
      .split(/\r?\n/)
      .includes(line);
  await openPreferences(evaluate);
  await until("the idle lock's minutes", () => shown(minutesField));
  await setMinutes(15);
  await until("the idle lock saved", () =>
    preferencesSay("vault_lock_minutes: 15"),
  );
  await setMinutes(0);
  await until("the idle lock saved as never", () =>
    preferencesSay("vault_lock_minutes: 0"),
  );
  step("the idle lock's minutes were set in Preferences and written");

  // How long job runs are kept (#510): this run's are all of today, so 30
  // days delete none and are saved without a question; then never again.
  const runDays = `${PREFERENCES} [name=preference-run-keep-days]`;
  const setRunDays = (days) =>
    evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(runDays)});
      field.value = ${JSON.stringify(String(days))};
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  await until("the days job runs are kept", () => shown(runDays));
  await setRunDays(30);
  await until("the days job runs are kept saved", () =>
    preferencesSay("run_keep_days: 30"),
  );
  if (await shown(`${PREFERENCES} [data-run-retention-question]`))
    fail("keeping runs for 30 days asked to delete some of today's");
  await setRunDays(0);
  await until("job runs kept for good again", () =>
    preferencesSay("run_keep_days: 0"),
  );
  step("the days job runs are kept were set in Preferences and written");

  // Locking when the computer locks or sleeps (#96): on as it starts,
  // turned off and on again, each written. The run cannot lock the
  // computer itself: the shell's tests give it those events.
  const withComputer = `${PREFERENCES} [name=vault-lock-with-computer]`;
  const withComputerChecked = () =>
    evaluate(
      `document.querySelector(${JSON.stringify(withComputer)})?.checked ?? null`,
    );
  await until("the lock with the computer shown", () => shown(withComputer));
  const label = await evaluate(
    `document.querySelector(${JSON.stringify(withComputer)}).closest("label").textContent`,
  );
  if (!label.includes("Lock when the computer locks or sleeps"))
    fail(`the lock with the computer reads "${label}"`);
  if ((await withComputerChecked()) !== true)
    fail("locking with the computer is not on as it starts");
  await mouseClick(evaluate, withComputer);
  await until("the lock with the computer saved as off", () =>
    preferencesSay("vault_lock_with_computer: false"),
  );
  if ((await withComputerChecked()) !== false)
    fail("the lock with the computer still shows on");
  await mouseClick(evaluate, withComputer);
  await until("the lock with the computer saved as on", () =>
    preferencesSay("vault_lock_with_computer: true"),
  );
  // What is watched is said (#355): the shell answers it once its watcher
  // has started, and the option says so exactly when the session locking
  // is not heard (a runner's session may refuse its notifications).
  const watchNote = `${PREFERENCES} [data-computer-watch]`;
  let watch = null;
  await until("the computer watcher says what it watches", async () => {
    watch = await invokeShell(evaluate, "computer_watch_status");
    return watch && watch.problem !== "not watched yet: starting";
  });
  if (!watch.locking) {
    await until("the option says the computer locking is not heard", () =>
      shown(watchNote),
    );
    const said = await evaluate(
      `document.querySelector(${JSON.stringify(watchNote)}).textContent`,
    );
    if (watch.problem && !said.includes(watch.problem))
      fail(`the note beside the option reads "${said}"`);
  } else if (await shown(watchNote)) {
    fail("the option says the computer is not watched while it is");
  }
  step(
    `what the computer watcher hears is said beside the option (locking ${watch.locking}, sleep ${watch.sleeping})`,
  );
  await closePreferences(evaluate);
  step("locking with the computer showed on, was turned off and on, written");
}

const NEW_MASTER_PASSWORD = "smoke n3w master password";

/**
 * Vault upkeep (#39), on the unlocked app `current`: the master password is
 * changed (a wrong current one refused), and after a restart only the new
 * one unlocks; the vault is turned off (the file goes) and the next start
 * has no unlock screen; then, turned on again and restarted, "start over"
 * from the unlock screen (its warning, Keep, then confirmed) deletes the
 * vault and the app opens with the keychain. Resolves to the last page.
 */
export async function vaultUpkeep({ current, vaultFile, hostRow, step }) {
  let page = current;
  const ev = (expression) => page.evaluate(expression);
  // The page changes with each restart; the mouse follows it.
  Object.defineProperty(ev, "devtools", { get: () => page.devtools });
  const shown = (selector) =>
    ev(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(ev, selector);
  const textOf = (selector) =>
    ev(
      `document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`,
    );
  const fillForm = (fields, form) =>
    ev(`(() => {
      const fields = ${JSON.stringify(fields)};
      const form = document.querySelector(${JSON.stringify(form)});
      for (const [name, value] of Object.entries(fields)) {
        const input = form.querySelector("[name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
      form.requestSubmit();
    })()`);
  const closeDialog = () => closePreferences(ev);
  const openSecurity = async (status) => {
    await clickOn("[data-open-preferences]");
    await until(`the vault ${status} in Preferences`, () =>
      shown(`[data-vault-status=${status}]`),
    );
  };
  const restart = async () => {
    page = await restartApp(page.app, page.devtools);
  };
  const unlockWith = (password) =>
    ev(`(() => {
      const form = document.querySelector("[data-unlock-screen] form");
      const input = form.querySelector("[name=vault-unlock-password]");
      input.value = ${JSON.stringify(password)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      form.requestSubmit();
    })()`);

  // Changing the password needs the current one.
  await openSecurity("unlocked");
  await clickOn("[data-vault=change]");
  await until("the change form", () => shown("[data-vault-change-form]"));
  await fillForm(
    {
      "vault-current": "not the master password",
      "vault-new": NEW_MASTER_PASSWORD,
      "vault-new-repeat": NEW_MASTER_PASSWORD,
    },
    "[data-vault-change-form]",
  );
  await until("a wrong current password refused", () =>
    shown("[data-vault-error]"),
  );
  await fillForm(
    {
      "vault-current": MASTER_PASSWORD,
      "vault-new": NEW_MASTER_PASSWORD,
      "vault-new-repeat": NEW_MASTER_PASSWORD,
    },
    "[data-vault-change-form]",
  );
  await until("the password changed", () => shown("[data-vault-done]"));
  await closeDialog();

  await restart();
  await until("the unlock screen", () => shown("[data-unlock-screen]"));
  await unlockWith(MASTER_PASSWORD);
  await until("the old password refused", () =>
    shown("[data-unlock-error=wrongPassword]"),
  );
  // Quit on the unlock screen ends the app (#127: untested until then);
  // it is started again. Clicked from a timer: the page goes with the app.
  await ev(
    `(setTimeout(() => document.querySelector("[data-unlock=quit]").click(), 200), true)`,
  );
  const quitting = page.app;
  await until(
    "the app ended by Quit on the unlock screen",
    async () => quitting.exitCode !== null || quitting.signalCode !== null,
  );
  try {
    page.devtools.close();
  } catch {
    // Gone with the app.
  }
  await browserEnded();
  {
    const app = startApp();
    const devtools = await connectDevTools();
    page = { app, devtools, evaluate: evaluateIn(devtools) };
  }
  await until("the unlock screen after Quit", () =>
    shown("[data-unlock-screen]"),
  );
  step("Quit on the unlock screen ended the app");
  await unlockWith(NEW_MASTER_PASSWORD);
  await until("the workspace after unlocking", () => shown(hostRow));
  step("the master password was changed: afterwards only the new one unlocked");

  // An older vault file put back (#98): used as it is, and said so after
  // the unlock until it is accepted.
  const older = readFileSync(vaultFile);
  await newProfile(ev);
  await fillForm(
    {
      "profile-name": "after-the-backup",
      "profile-username": USERNAME,
      "profile-password": PASSWORD,
    },
    `${CREDENTIALS} form`,
  );
  await until("the profile listed", () =>
    shown(`${CREDENTIALS}[data-mode=list] [data-profile="after-the-backup"]`),
  );
  await showSideView(ev, "hosts");
  writeFileSync(vaultFile, older);
  await restart();
  await until("the unlock screen", () => shown("[data-unlock-screen]"));
  await unlockWith(NEW_MASTER_PASSWORD);
  await until("the older vault file said", () =>
    shown("[data-vault-notice=older]"),
  );
  await checkContrast(ev, "older vault file");
  // The vault card with the other bottom notices up (the restore bar's
  // card, when the last layout is on offer): laid out one above the other
  // at a narrow, a middle and a wide window, none covering another.
  const upTogether = await bottomNoticesClear(
    ev,
    "the vault card",
    ["[data-vault-notice=older]"],
    [600, 1000, 1400],
  );
  step(
    `the bottom notices (${upTogether.join(", ")}) did not cover each other at 600, 1000 and 1400 px`,
  );
  await clickOn("button[data-vault-notice=accept]");
  await until(
    "the older file accepted",
    async () => !(await shown("[data-vault-notice]")),
  );
  await restart();
  await until("the unlock screen", () => shown("[data-unlock-screen]"));
  await unlockWith(NEW_MASTER_PASSWORD);
  await until("the workspace after unlocking", () => shown(hostRow));
  await sleep(500);
  if (await shown("[data-vault-notice]")) {
    fail("the accepted vault file is still called older");
  }
  step("an older vault file put back was used, said so, and accepted");

  // The vault's file coming back (a restored backup) beside a login changed
  // in the keychain since (#520): both stay until one is chosen.
  const turnOff = async () => {
    await openSecurity("unlocked");
    await clickOn("[data-vault=turn-off]");
    await until("the turn-off form", () => shown("[data-vault-off-form]"));
    await fillForm(
      { "vault-off-password": NEW_MASTER_PASSWORD },
      "[data-vault-off-form]",
    );
    await until("the keychain in use again", () =>
      shown("[data-vault-status=off]"),
    );
    if (existsSync(vaultFile)) fail("turning the vault off left its file");
    await closeDialog();
  };
  const workspace = await openRoot(ev);
  const saveCameBack = (previous, username) =>
    invokeShell(ev, "profile_save", {
      workspace,
      previous,
      draft: {
        name: "came-back",
        username,
        auth: { kind: "password", password: PASSWORD },
      },
    });
  await saveCameBack(null, "in-the-vault");
  const cameBack = readFileSync(vaultFile);
  await turnOff();
  await saveCameBack("came-back", "in-the-keychain");
  writeFileSync(vaultFile, cameBack);
  // Whatever asks for the store next finds the file there.
  await invokeShell(ev, "vault_status");
  await until("the vault found locked", () =>
    shown("[data-status-line] [data-status-vault=locked]"),
  );
  await clickOn("[data-status-line] [data-vault-unlock]");
  await until("the master password asked over the window", () =>
    shown("[data-vault-unlock-card] [name=vault-unlock-card-password]"),
  );
  await ev(`(() => {
    const input = document.querySelector("[name=vault-unlock-card-password]");
    input.value = ${JSON.stringify(NEW_MASTER_PASSWORD)};
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.form.requestSubmit();
  })()`);
  const cameBackRow =
    "[data-vault-notice=undecided] [data-undecided-login=came-back]";
  await until("the login to choose", () => shown(cameBackRow));
  const both = await textOf(cameBackRow);
  if (!both.includes("in-the-vault") || !both.includes("in-the-keychain")) {
    fail(`the login to choose: ${both}`);
  }
  await checkContrast(ev, "logins to choose");
  await bottomNoticesClear(
    ev,
    "the logins to choose",
    ["[data-vault-notice=undecided]"],
    [600, 1400],
  );
  await clickOn(`${cameBackRow} input[value=keychain]`);
  await clickOn("button[data-undecided=keep]");
  await until(
    "nothing left to choose",
    async () => !(await shown("[data-vault-notice]")),
  );
  const { profiles: stored } = await invokeShell(ev, "profiles_list");
  const chosen = stored.find((profile) => profile.name === "came-back");
  if (chosen?.username !== "in-the-keychain") {
    fail(`the login kept: ${JSON.stringify(chosen)}`);
  }
  step(
    "a vault file that came back asked which of two logins to keep, and kept the one chosen",
  );

  // Turning the vault off asks for the password, then removes the file.
  await turnOff();
  await restart();
  await until("the workspace without unlocking", () => shown(hostRow));
  if (await shown("[data-unlock-screen]")) {
    fail("an unlock screen after turning the vault off");
  }
  step("the vault was turned off: no file, and no unlock screen at start");

  // Turned on again, then started over from the unlock screen.
  await openSecurity("off");
  await clickOn("[data-vault=turn-on]");
  await until("the turn-on form", () => shown("[data-vault-form]"));
  await fillForm(
    { "vault-password": MASTER_PASSWORD, "vault-repeat": MASTER_PASSWORD },
    "[data-vault-form]",
  );
  await until("the vault in use", () => shown("[data-vault-status=unlocked]"));
  await closeDialog();
  // A profile kept only in the vault, which starting over deletes.
  await newProfile(ev);
  await fillForm(
    {
      "profile-name": "vault-login",
      "profile-username": USERNAME,
      "profile-password": PASSWORD,
    },
    `${CREDENTIALS} form`,
  );
  await until("the profile listed", () =>
    shown(`${CREDENTIALS}[data-mode=list] [data-profile="vault-login"]`),
  );
  await showSideView(ev, "hosts");

  // The vault file gone while the vault is on (#98): the window opens
  // without the unlock screen, says the file is missing, and the keychain
  // is not used in its place; put back and looked for again, it unlocks.
  const kept = readFileSync(vaultFile);
  rmSync(vaultFile);
  await restart();
  await until("the missing vault file said", () =>
    shown("[data-vault-notice=missing]"),
  );
  await until("the workspace with the file missing", () => shown(hostRow));
  if (await shown("[data-unlock-screen]")) {
    fail("an unlock screen while the vault file is missing");
  }
  await checkContrast(ev, "missing vault file");
  writeFileSync(vaultFile, kept);
  // Any use of the vault in between finds the file by itself: the notice goes
  // and the status line offers Unlock. So looked for and pressed in one go.
  const looked = await ev(`(() => {
    const again = document.querySelector("button[data-vault-notice=look-again]");
    again?.click();
    return again !== null;
  })()`);
  if (looked) {
    await until("the unlock screen once the file is back", () =>
      shown("[data-unlock-screen]"),
    );
    await unlockWith(MASTER_PASSWORD);
    await until(
      "the unlock screen gone",
      async () => !(await shown("[data-unlock-screen]")),
    );
  } else {
    await until("the status line's Unlock once the file is back", () =>
      shown("[data-status-line] [data-vault-unlock]"),
    );
    await clickOn("[data-status-line] [data-vault-unlock]");
    await until("the master password asked over the window", () =>
      shown("[data-vault-unlock-card]"),
    );
    await ev(`(() => {
      const input = document.querySelector("[data-vault-unlock-card] [name=vault-unlock-card-password]");
      input.value = ${JSON.stringify(MASTER_PASSWORD)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.form.requestSubmit();
    })()`);
    await until("the vault unlocked on the status line", () =>
      shown("[data-status-line] [data-status-vault=unlocked]"),
    );
  }
  step(
    "the vault file gone was said, nothing locked out, and put back it unlocked",
  );

  await restart();
  await until("the unlock screen", () => shown("[data-unlock-screen]"));
  await clickOn("[data-unlock=start-over]");
  const warning = await until("the start-over warning", () =>
    textOf("[data-start-over-warning]"),
  );
  if (!/profiles/.test(warning) || !/secrets/.test(warning)) {
    fail(`the start-over warning: ${warning}`);
  }
  if (!/gone/.test(warning)) fail(`the start-over warning: ${warning}`);
  await checkContrast(ev, "start over");
  await clickOn("[data-start-over=cancel]");
  await until("back at the unlock form", () =>
    shown("[data-unlock-screen] [name=vault-unlock-password]"),
  );
  if (!existsSync(vaultFile)) fail("keeping the vault deleted it");
  await clickOn("[data-unlock=start-over]");
  await until("the start-over confirmation", () =>
    shown("[data-start-over=confirm]"),
  );
  await clickOn("[data-start-over=confirm]");
  await until(
    "the unlock screen gone",
    async () => !(await shown("[data-unlock-screen]")),
  );
  await until("the workspace after starting over", () => shown(hostRow));
  if (existsSync(vaultFile)) fail("starting over left the vault file");
  await openProfiles(ev);
  await until("the vault-login profile shown as not set up", () =>
    shown(`${CREDENTIALS} [data-profile="vault-login"][data-profile-missing]`),
  );
  if (
    await shown(`${CREDENTIALS} [data-profile]:not([data-profile-missing])`)
  ) {
    fail("a profile is left after starting over");
  }
  if (!(await shown(`${CREDENTIALS} [data-credentials-vault=off]`))) {
    fail("the Credentials view does not say the vault is off");
  }
  await showSideView(ev, "hosts");
  await openSecurity("off");
  await closeDialog();
  step(
    "started over from the unlock screen: warned, vault deleted, no profiles left",
  );
  return noKeychain({ current: page, vaultFile, step });
}

/**
 * A system without a keychain (#57, Linux), played on Windows by starting
 * the app with `ENODIX_CREDENTIAL_STORE=none`: Preferences say the vault
 * is the only store; saving a profile explains it and offers the vault,
 * turned on from there, after which the profile typed is saved into it;
 * turning the vault off explains there is no other store and leaves it.
 * Resolves to the last page.
 */
export async function noKeychain({ current, vaultFile, step }) {
  const page = await restartApp(current.app, current.devtools, {
    ENODIX_CREDENTIAL_STORE: "none",
  });
  const ev = page.evaluate;
  const shown = (selector) =>
    ev(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(ev, selector);
  const textOf = (selector) =>
    ev(
      `document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`,
    );
  const fillForm = (fields, form) =>
    ev(`(() => {
      const fields = ${JSON.stringify(fields)};
      const form = document.querySelector(${JSON.stringify(form)});
      for (const [name, value] of Object.entries(fields)) {
        const input = form.querySelector("[name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
      form.requestSubmit();
    })()`);
  const closeDialog = () => closePreferences(ev);
  const profilesDialog = CREDENTIALS;

  await until("the workspace without a keychain", () =>
    shown('nav [data-host="vault-r1.yaml"]'),
  );
  if (existsSync(vaultFile)) fail("a vault file before turning it on");
  await clickOn("[data-open-preferences]");
  await until("Preferences without a keychain", () =>
    shown("[data-vault-status=off][data-vault-keychain=false]"),
  );
  if (
    !/only be kept in the vault/.test(await textOf("[data-vault-no-keychain]"))
  )
    fail("Preferences do not say the vault is the only store");
  await closeDialog();

  await openProfiles(ev);
  await until("the Credentials view's vault note", () =>
    shown(`${profilesDialog} [data-profiles-needs-vault]`),
  );
  // Why there is no keychain, said plainly (#97): on Linux, no Secret
  // Service in the session; here the variable that turns it off.
  const absent = await textOf(`${profilesDialog} [data-profiles-no-keychain]`);
  if (
    !/No keychain is available here/.test(absent) ||
    !/ENODIX_CREDENTIAL_STORE=none/.test(absent) ||
    !/only in the vault/.test(absent)
  )
    fail(`the Credentials view on the missing keychain: ${absent}`);
  step("without a keychain, the Credentials view said why");
  await newProfile(ev);
  await fillForm(
    {
      "profile-name": "vault-login",
      "profile-username": USERNAME,
      "profile-password": PASSWORD,
    },
    `${profilesDialog} form`,
  );
  const why = await until("saving explains the vault", () =>
    textOf(`${profilesDialog} [data-needs-vault=explain]`),
  );
  if (!/no keychain/.test(why) || !/Turn the vault on/.test(why))
    fail(`the explanation on saving: ${why}`);
  await clickOn(`${profilesDialog} [data-needs-vault-action=turn-on]`);
  await until("the vault form inside the Credentials view", () =>
    shown(`${profilesDialog} [data-needs-vault=turn-on] [data-vault-form]`),
  );
  if (/keychain/.test(await textOf(`${profilesDialog} [data-vault-warning]`)))
    fail("the vault warning speaks of a keychain where there is none");
  await fillForm(
    { "vault-password": MASTER_PASSWORD, "vault-repeat": MASTER_PASSWORD },
    `${profilesDialog} [data-vault-form]`,
  );
  await until("the profile saved into the vault", () =>
    shown(
      `${profilesDialog} [data-profile="vault-login"]:not([data-profile-missing])`,
    ),
  );
  await until("the vault unlocked in the Credentials view", () =>
    shown(`${profilesDialog} [data-credentials-vault=unlocked]`),
  );
  if (!existsSync(vaultFile)) fail("no vault file after turning it on");
  if (await shown(`${profilesDialog} [data-profiles-needs-vault]`))
    fail("the vault note stayed after turning the vault on");
  if (!(await shown(`${profilesDialog} [data-profiles-no-keychain]`)))
    fail("the missing keychain went unsaid once the vault was on");
  await showSideView(ev, "hosts");
  step(
    "without a keychain, saving a profile offered the vault, and the profile went into it",
  );

  await clickOn("[data-open-preferences]");
  await until("the vault on without a keychain", () =>
    shown("[data-vault-status=unlocked][data-vault-keychain=false]"),
  );
  await clickOn("[data-vault=turn-off]");
  const off = await until("turning off explained", () =>
    textOf("[data-vault-off-no-keychain]"),
  );
  if (!/no other store/.test(off))
    fail(`turning off without a keychain: ${off}`);
  if (await shown("[data-vault-off-form]"))
    fail("a turn-off form where there is no keychain");
  await clickOn("[data-vault-off-no-keychain] [data-vault=cancel]");
  await until(
    "the explanation closed",
    async () => !(await shown("[data-vault-off-no-keychain]")),
  );
  if (!existsSync(vaultFile)) fail("the vault file went");
  await closeDialog();
  step(
    "without a keychain, turning the vault off said there is no other store",
  );
  await closingTheMainWindow({ app: page.app, evaluate: ev, step });
  return page.devtools;
}

/**
 * Closing the main window closes the detached ones (#77), and so the app:
 * a run window (of a run that is gone: it says so) is opened, then the
 * main window is closed.
 */
async function closingTheMainWindow({ app, evaluate, step }) {
  const label = "run-2000-01-01_00-00-00";
  const root = JSON.stringify(await openRoot(evaluate));
  await evaluate(
    `window.__TAURI_INTERNALS__.invoke("window_detach_run", { workspace: ${root}, run: "2000-01-01_00-00-00" })`,
  );
  const window = await connectWindow(label);
  await until("the gone run's window says so", () =>
    window.evaluate(
      `!!document.querySelector("[data-detached] [data-run-gone]")`,
    ),
  );
  window.devtools.close();
  // A config history window too (#78), for a host the workspace may lack.
  const host = "Jobs/jobs-r1.yaml";
  await evaluate(
    `window.__TAURI_INTERNALS__.invoke("window_detach_configs", { workspace: ${root}, host: ${JSON.stringify(host)} })`,
  );
  const configWindow = await connectWindow(
    `config-${Buffer.from(host, "utf8").toString("hex")}`,
  );
  await until("the config history's window", () =>
    configWindow.evaluate(
      `!!document.querySelector("[data-detached=configs]")`,
    ),
  );
  await checkOwnFrame(configWindow.evaluate, "the config history's window");
  const titled = await configWindow.evaluate(
    `document.querySelector("[data-window-bar] [data-window-title]")?.textContent ?? ""`,
  );
  if (!titled.includes("config history"))
    fail(`the config history's window bar says "${titled}"`);
  const least = await narrowFrame(
    configWindow.evaluate,
    "the config history's window",
    420,
  );
  step(
    `at its narrowest (${least} px) the config history's window's three buttons stayed whole inside it at its top right, over nothing, beside its title that drags it, and Maximize and Restore answered`,
  );
  configWindow.devtools.close();
  // The main window's own Close button (#80) ends the app.
  await mouseClick(evaluate, `[data-window-control=close]`, { mayClose: true });
  await until(
    "the app ended with its main window",
    () => app.exitCode !== null,
    15_000,
  );
  step(
    "the config history's window has the app's own frame; the main window's Close button closed the run and config history windows and ended the app",
  );
}
