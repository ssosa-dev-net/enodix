// Areas of the end-to-end smoke test (scripts/smoke.mjs). Python: its setup, script jobs, scripts that drive a session, filling hosts in.

import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  DEVICE_PORT,
  JOB_TAB,
  PASSWORD,
  RUN_TAB,
  SHOWN_SESSION,
  TELNET_PORT,
  USERNAME,
  appData,
  clickButton,
  closePreferences,
  closeTabOf,
  expandFolder,
  fail,
  hostAction,
  mouseClick,
  mouseClickElement,
  openRun,
  openScriptJob,
  sendWaitingLogins,
  sessionAction,
  showDetails,
  showSessionTab,
  showSideView,
  until,
  workspace,
} from "./helpers.mjs";

/** The review of a fill-in run on screen (#73). */
const ENRICH_TAB = ".slot.view:not([hidden]) [data-view=enrich]";

/** The Python setup tab on screen (#73). */
const PYTHON_SETUP_TAB = ".slot.view:not([hidden]) [data-view=python-setup]";

/** Where the smoke's script jobs keep their scripts (removed after). */
const BRIDGE_SCRIPT = "Jobs/bridge_check.py";

const SLOW_SCRIPT = "Jobs/bridge_slow.py";

/**
 * The script a script job (#52) runs against the example server: it lists
 * the inventory the job gives it (only the Jobs folder's hosts), reads the
 * SSH banner of each SSH host itself and asks the app for its login (the
 * username only is printed), then exits 0.
 */
const BRIDGE_SCRIPT_TEXT = `import socket
import sys

import enodix

export = enodix.inventory()
print("hosts", len(export["hosts"]))
for host in export["hosts"]:
    print("target", host["id"])
    if host["settings"]["protocol"] != "ssh":
        continue
    with socket.create_connection((host["address"], host["settings"]["port"]), timeout=10) as s:
        banner = s.recv(256).decode("ascii", "replace").strip()
    print("banner", host["id"], banner)
    print("login", host["id"], enodix.credentials(None, host["id"])["username"])
print("finished on stderr", file=sys.stderr)
`;

/**
 * Before Python is set up, "Run script…" lists the workspace's scripts but
 * says how to turn Python on instead of running one.
 */
export async function scriptJobWithoutPython({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const dialog = JOB_TAB;
  writeFileSync(join(workspace, BRIDGE_SCRIPT), BRIDGE_SCRIPT_TEXT);
  await openScriptJob(evaluate);
  const shown = await until("the scripts listed, Python off", () =>
    evaluate(`(() => {
      const d = document.querySelector(${json(dialog)});
      const scripts = [...d.querySelectorAll("[name=job-script] option")].map((o) => o.value);
      const off = d.querySelector("[data-job-python-off]");
      // Not while the interpreter is still being checked.
      return scripts.length > 0 && off && !/Checking/.test(off.textContent) && {
        scripts,
        off: off.textContent,
        preferences: !!d.querySelector("[data-job-python-preferences]"),
      };
    })()`),
  );
  if (!shown.scripts.includes(BRIDGE_SCRIPT))
    fail(`the scripts listed: ${json(shown.scripts)}`);
  if (!/Python features are off/.test(shown.off) || !shown.preferences)
    fail(`run script without Python: ${json(shown)}`);
  await screenshot("script-job-python-off");
  step(
    "Run script… lists the workspace's scripts and, without Python, says how to set it up",
  );
  await mouseClick(evaluate, `${dialog} [data-job=dismiss]`);
  await until(
    "the run-script dialog closed",
    async () => !(await evaluate(`!!document.querySelector("${dialog}")`)),
  );
}

/**
 * Script jobs (#52), with the app's environment set up by pythonSetup: a
 * script runs for the Jobs folder's hosts (pre-flight and the production
 * confirmation as for snippets), sees only them, reaches the example
 * server and gets a login from the app; its output streams into the
 * job tab and the run tab (searchable) and it ends by exit status. A
 * second, slow script is cancelled, keeping its output. Skipped without a
 * Python 3.10+.
 */
export async function pythonBridge({ evaluate, screenshot, step, ready }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const pickScript = (path) =>
    evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-script]");
      select.value = ${json(path)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const result = () =>
    evaluate(`(() => {
      const row = document.querySelector('${dialog} [data-job-result="script"]');
      return row && {
        state: row.dataset.hostState,
        exit: row.dataset.exitStatus ?? null,
        reason: row.querySelector("[data-job-reason]")?.textContent ?? "",
        output: row.querySelector("[data-job-output]").textContent,
      };
    })()`);
  const slowFile = join(workspace, SLOW_SCRIPT);
  try {
    if (!ready) {
      step("pythonBridge SKIPPED: no Python 3.10 or newer on this machine");
      return;
    }
    writeFileSync(
      slowFile,
      `import time\nprint("waiting for ever", flush=True)\ntime.sleep(120)\nprint("never")\n`,
    );
    await openScriptJob(evaluate);
    await until("the bridge script listed", () =>
      exists(`${dialog} [name=job-script] option[value="${BRIDGE_SCRIPT}"]`),
    );
    if (await exists(`${dialog} [data-job-python-off]`))
      fail("Python is ready, yet the run-script dialog says it is off");
    await pickScript(BRIDGE_SCRIPT);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the script's pre-flight", () => atStep("preflight"));
    const plan = await evaluate(`(() => {
      const d = document.querySelector("${dialog}");
      return {
        hosts: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost).sort(),
        production: d.querySelector("[data-job-production-names]")?.textContent ?? "",
        startDisabled: d.querySelector("[data-job=start]").disabled,
        parallel: !!d.querySelector("[data-job-parallel]"),
        unencrypted: [...d.querySelectorAll("[data-job-host]")]
          .filter((r) => r.querySelector("[data-job-unencrypted]"))
          .map((r) => r.dataset.jobHost),
        legacy: d.querySelector("[data-job-legacy-crypto-hosts]")?.textContent.trim() ?? "",
      };
    })()`);
    if (plan.legacy !== "jobs-odd")
      fail(`the hosts with legacy crypto on: ${json(plan)}`);
    step(
      "a script job's pre-flight names the hosts with Legacy crypto on (#496)",
    );
    const targets = [
      "Jobs/jobs-odd.yaml",
      "Jobs/jobs-r1.yaml",
      "Jobs/jobs-telnet.yaml",
    ];
    if (json(plan.hosts) !== json(targets))
      fail(`the script's pre-flight lists ${json(plan)}`);
    if (plan.production !== "jobs-r1" || !plan.startDisabled || plan.parallel)
      fail(`the script's production confirmation: ${json(plan)}`);
    // A script picks its own way to a host: even the telnet host is not
    // marked unencrypted here, only in a snippet or backup job (#134).
    if (json(plan.unencrypted) !== json([]))
      fail(`a script's pre-flight marks ${json(plan.unencrypted)} unencrypted`);
    step(
      "a script job's pre-flight marks no host as telnet (unencrypted) (#134)",
    );
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until("the script's start enabled", () =>
      evaluate(
        `!document.querySelector("${dialog} [data-job=start]").disabled`,
      ),
    );
    await screenshot("script-job-preflight");
    step("a script job's pre-flight lists its hosts and confirms production");

    await clickOn(`${dialog} [data-job=start]`);
    await until(
      "the script finished",
      () => exists(`${dialog} [data-job-progress][data-finished]`),
      60000,
    );
    const done = await result();
    const lines = done.output.split("\n").filter(Boolean);
    const expected = [
      "hosts 3",
      ...targets.map((id) => `target ${id}`),
      "login Jobs/jobs-r1.yaml " + USERNAME,
      "finished on stderr",
    ];
    if (done.state !== "done" || done.exit !== "0")
      fail(`the script job ended ${json(done)}`);
    for (const line of expected)
      if (!lines.includes(line))
        fail(`the script's output lacks ${json(line)}: ${done.output}`);
    if (
      !lines.some((line) => /^banner Jobs\/jobs-r1\.yaml SSH-2\.0-/.test(line))
    )
      fail(`the script did not reach the example server: ${done.output}`);
    if (done.output.includes(PASSWORD))
      fail("the script job's output shows the password");
    await screenshot("script-job-done");
    step(
      "the script saw only the job's hosts, reached the example server, got its login, and succeeded by exit status",
    );

    // The run's tab keeps it: one output, its exit status, searchable.
    await clickOn(`${dialog} [data-job=view]`);
    await until("the script run in its tab", () =>
      exists(`${RUN_TAB} [data-run-host="script"]`),
    );
    if (await exists(dialog)) fail("Open run left the job tab open");
    const kept = await until("the kept script output", () =>
      evaluate(`(() => {
        const view = document.querySelector("${RUN_TAB}");
        const output = view.querySelector('[data-run-output="script"]')?.textContent ?? "";
        return output.includes("finished on stderr") && {
          exit: view.querySelector('[data-run-host="script"] [data-run-exit-status]')?.dataset.runExitStatus,
          targets: [...view.querySelectorAll("[data-run-target]")].map((r) => r.dataset.runTarget).sort(),
        };
      })()`),
    );
    if (kept.exit !== "0" || json(kept.targets) !== json(targets))
      fail(`the kept script run: ${json(kept)}`);
    await evaluate(`(() => {
      const input = document.querySelector("${RUN_TAB} [name=run-search]");
      input.value = "banner";
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await mouseClick(evaluate, `${RUN_TAB} [data-run-action=search]`);
    const hit = await until("the search in the script's output", () =>
      evaluate(
        `document.querySelector('${RUN_TAB} [data-search-hit="script"]')?.dataset.count ?? null`,
      ),
    );
    // jobs-r1 and jobs-odd are SSH hosts; jobs-telnet is not.
    if (hit !== "2")
      fail(`"banner" found on ${hit} lines of the script's output`);
    step(
      "the script run is kept: its output, exit status and targets, searchable",
    );
    // Run again plans the same script for the same target.
    await clickOn(`${RUN_TAB} [data-run-action=again]`);
    const again = await until("the script planned again", () =>
      evaluate(`(() => {
        const d = document.querySelector("${dialog}[data-step=preflight]");
        return d && {
          summary: d.querySelector("[data-job-summary]").textContent,
          hosts: d.querySelectorAll("[data-job-host]").length,
        };
      })()`),
    );
    if (!again.summary.includes(BRIDGE_SCRIPT) || again.hosts !== 3)
      fail(`Run again of the script run: ${json(again)}`);
    step("Run again plans the same script for the same hosts");
    await clickOn(`${dialog} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    await closeTabOf(evaluate, ".slot[data-view-slot=run]");

    // A script that does not end is cancelled, keeping its output.
    await openScriptJob(evaluate);
    await until("the slow script listed", () =>
      exists(`${dialog} [name=job-script] option[value="${SLOW_SCRIPT}"]`),
    );
    await pickScript(SLOW_SCRIPT);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the slow script's pre-flight", () => atStep("preflight"));
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until("the slow script's start enabled", () =>
      evaluate(
        `!document.querySelector("${dialog} [data-job=start]").disabled`,
      ),
    );
    await clickOn(`${dialog} [data-job=start]`);
    await until(
      "the slow script's first line while it runs",
      async () => {
        const shown = await result();
        return (
          shown?.state === "running" &&
          shown.output.includes("waiting for ever")
        );
      },
      30000,
    );
    step("a script job's output appears while it runs");
    await clickOn(`${dialog} [data-job=cancel]`);
    await until("the slow script cancelled", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    const cancelled = await result();
    if (
      cancelled.state !== "cancelled" ||
      !cancelled.output.includes("waiting for ever") ||
      cancelled.output.includes("never")
    )
      fail(`the cancelled script: ${json(cancelled)}`);
    step("cancelling a script job stops it and keeps its output");
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
  } finally {
    rmSync(join(workspace, BRIDGE_SCRIPT), { force: true });
    rmSync(slowFile, { force: true });
  }
}

/** The script of {@link scriptDrivesASession} and the host it drives, a
 * telnet host on the example server's telnet device (both removed after). */
const SESSION_SCRIPT = "Jobs/session_drive.py";

const SESSION_HOST = "Jobs/session-telnet.yaml";

/**
 * It asks for the open session to session-telnet, says what it was granted,
 * then waits until the grant ends (the user takes it back) and checks
 * that nothing more goes: it never types into the device.
 */
const SESSION_SCRIPT_TEXT = `import time

import enodix

held = enodix.session("session-telnet")
print("granted", held.name, flush=True)
ended = None
until = time.time() + 90
while time.time() < until and ended is None:
    for now in enodix.granted_sessions():
        if now.id == held.id and now.ended:
            ended = now.ended
    time.sleep(0.3)
print("ended", ended, flush=True)
try:
    held.send("never sent")
    print("sent after the end")
except enodix.CliFailed:
    print("refused after the end")
`;

/**
 * A script job drives an open session only once the user grants it (#161):
 * with a session open to session-telnet, a script job asks for it; the grant
 * card names the job and the session, ticks none, and takes no answer at
 * first; ticked and allowed, the script holds it and the card lists it
 * with Take back; taken back, the script is told and can send nothing. The
 * Credentials view then lists the session and the refused send (#484).
 * SKIPPED without Python.
 */
export async function scriptDrivesASession({
  evaluate,
  screenshot,
  step,
  ready,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const scriptFile = join(workspace, SESSION_SCRIPT);
  const hostFile = join(workspace, SESSION_HOST);
  const status = () =>
    evaluate(
      `document.querySelector("${SHOWN_SESSION} [role=status]")?.textContent ?? ""`,
    );
  const output = () =>
    evaluate(
      `document.querySelector('${dialog} [data-job-result="script"] [data-job-output]')?.textContent ?? ""`,
    );
  if (!ready) {
    step(
      "scriptDrivesASession SKIPPED: no Python 3.10 or newer on this machine",
    );
    return;
  }
  let tab = null;
  try {
    writeFileSync(scriptFile, SESSION_SCRIPT_TEXT);
    writeFileSync(
      hostFile,
      `address: 127.0.0.1\nprotocol: telnet\nport: ${TELNET_PORT}\n`,
    );
    // A session to session-telnet, open in its tab.
    const folderRow = 'nav button[data-item=folder][data-path="Jobs"]';
    const hostRow = `nav [data-host="${SESSION_HOST}"]`;
    await until("the Jobs folder in the tree", () => exists(folderRow));
    await expandFolder(evaluate, folderRow);
    await until("session-telnet in the tree", () => exists(hostRow));
    await clickOn(hostRow);
    await showDetails(evaluate);
    await until("session-telnet's way in", () =>
      exists(".side [data-ways-in] [data-connect=default]"),
    );
    await clickOn(".side [data-ways-in] [data-connect=default]");
    await until(
      "the session to session-telnet connected",
      async () => (await status()) === "Connected",
    );
    tab = await evaluate(
      `document.querySelector("${SHOWN_SESSION}")?.dataset.tab ?? null`,
    );

    await openScriptJob(evaluate);
    await until("the session script listed", () =>
      exists(`${dialog} [name=job-script] option[value="${SESSION_SCRIPT}"]`),
    );
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-script]");
      select.value = ${json(SESSION_SCRIPT)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the session script's pre-flight", () =>
      exists(`${dialog}[data-step=preflight]`),
    );
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until("the session script's start enabled", () =>
      evaluate(
        `!document.querySelector("${dialog} [data-job=start]").disabled`,
      ),
    );
    await clickOn(`${dialog} [data-job=start]`);

    // The grant card: the job, when its run started and the session
    // named, none ticked, held.
    const card = "[data-script-question=grant]";
    await until("the grant card", () => exists(card), 60000);
    const shown = await evaluate(`(() => {
      const card = document.querySelector("${card}");
      return {
        job: card.querySelector("[data-script-question-job]").textContent.replace(/\\s+/g, " "),
        offered: [...card.querySelectorAll("[data-script-offered]")].map((o) => o.textContent.trim()),
        ticked: card.querySelectorAll("[data-script-offered] input:checked").length,
        allowDisabled: card.querySelector("[data-script-question-allow]").disabled,
      };
    })()`);
    if (
      !shown.job.includes(SESSION_SCRIPT) ||
      !shown.job.includes("(run started ") ||
      !shown.job.includes("session-telnet") ||
      shown.offered.length !== 1 ||
      !shown.offered[0].startsWith("session-telnet") ||
      shown.ticked !== 0 ||
      !shown.allowDisabled
    )
      fail(`the grant card: ${json(shown)}`);
    await until(
      "the grant card takes answers",
      async () => !(await exists(`${card}[data-card-held]`)),
    );
    await clickOn(`${card} [data-script-offered] input`);
    await until("a session ticked", () =>
      evaluate(
        `!document.querySelector("${card} [data-script-question-allow]").disabled`,
      ),
    );
    await screenshot("script-session-grant");
    await clickOn(`${card} [data-script-question-allow]`);
    await until("the script granted the session", async () =>
      (await output()).includes("granted session-telnet"),
    );
    if (await exists(card)) fail("the grant card stayed after the answer");
    step(
      "a script job asks for an open session; the grant card names the job and the session, ticks none, and lets it drive what the user ticked (#161)",
    );

    // What scripts drive, with Take back.
    const grant = "[data-script-grant]";
    await until("the grant listed", () => exists(grant));
    const listed = await evaluate(
      `document.querySelector("${grant}").textContent.replace(/\\s+/g, " ")`,
    );
    if (!listed.includes(SESSION_SCRIPT) || !listed.includes("session-telnet"))
      fail(`the grant listed as ${json(listed)}`);
    await screenshot("script-session-held");
    await clickOn(`${grant} [data-script-grant-revoke]`);
    await until(
      "the grant gone from the list",
      async () => !(await exists(grant)),
    );
    await until(
      "the script finished",
      () => exists(`${dialog} [data-job-progress][data-finished]`),
      60000,
    );
    const done = (await output()).split("\n").filter(Boolean);
    for (const line of [
      "granted session-telnet",
      "ended the user took it back",
      "refused after the end",
    ])
      if (!done.includes(line))
        fail(`the session script's output lacks ${json(line)}: ${json(done)}`);
    step(
      "taken back from the list, the grant ends: the script is told and can send nothing more (#161)",
    );
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));

    // Listed under "Asked by programs": the session it was let into, and
    // its send after the end, refused (#484).
    await showSideView(evaluate, "credentials");
    const entry = (list) =>
      evaluate(
        `document.querySelector('[data-agent-requests="${list}"] [data-agent-request="${SESSION_HOST}"]')?.textContent.replace(/\\s+/g, " ") ?? ""`,
      );
    await until("the script's session listed", async () =>
      (await entry("sessions")).includes("let in"),
    );
    const refusal = await entry("sessions-refused");
    if (
      !(await entry("sessions")).includes(`job ${SESSION_SCRIPT}`) ||
      !refusal.includes("the user took it back") ||
      refusal.includes("never sent")
    )
      fail(
        `the script's session listed as ${json(await entry("sessions"))}, its refusal as ${json(refusal)}`,
      );
    await screenshot("script-session-asked");
    await showSideView(evaluate, "hosts");
    step(
      "the Credentials view lists the session a script was let into, and what it was refused there, without what it sent (#484)",
    );
  } finally {
    if (tab !== null) {
      await showSessionTab(evaluate, "session-telnet").catch(() => {});
      await sessionAction(evaluate, "disconnect").catch(() => {});
      await closeTabOf(evaluate, `.slot[data-tab="${tab}"]`).catch(() => {});
    }
    rmSync(scriptFile, { force: true });
    rmSync(hostFile, { force: true });
  }
}

/** A stand-in for NAPALM, put into the smoke's own Python environment. */
const FAKE_NAPALM = `"""NAPALM stood in for by the smoke test: facts made up per driver."""


def get_network_driver(name):
    class Device:
        def __init__(self, hostname, username, password, timeout=60, optional_args=None):
            if not username or not password:
                raise ValueError("no login was handed over")
            self.port = (optional_args or {}).get("port")

        def open(self):
            pass

        def get_facts(self):
            return {
                "vendor": {"ios": "Cisco", "eos": "Arista"}.get(name, name),
                "model": name + "-smoke",
                "serial_number": "SN-%s-%s" % (name, self.port),
                "os_version": "1.2.3",
                "hostname": "lab-r1",
            }

        def close(self):
            pass

    return Device
`;

/**
 * Fill in from devices (#55): on a folder with an IOS host (a typed vendor),
 * an EOS host and an FRR host (no NAPALM driver). Without NAPALM every host
 * fails saying so; with a stand-in NAPALM in the smoke's environment the
 * review shows new and replacing values, applying fills the empty ones and
 * keeps the typed vendor, and the host's own "Fill in from device" with the
 * host ticked replaces it. SKIPPED without Python.
 */
export async function enrichment({ evaluate, screenshot, step, ready }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = JOB_TAB;
  const review = ENRICH_TAB;
  const folder = join(workspace, "Enrich");
  if (!ready) {
    step("enrichment SKIPPED: no Python 3.10 or newer on this machine");
    return;
  }
  const site = spawnSync(
    ready,
    ["-c", "import sysconfig; print(sysconfig.get_paths()['purelib'])"],
    { encoding: "utf8", windowsHide: true },
  );
  if (site.status !== 0)
    fail(`the environment's site-packages: ${site.stderr}`);
  const fakeNapalm = join(site.stdout.trim(), "napalm");
  const r1File = join(folder, "enrich-r1.yaml");
  try {
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "_folder.yaml"),
      `credential_profile: jobs-login\nport: ${DEVICE_PORT}\n`,
    );
    writeFileSync(
      r1File,
      "address: 127.0.0.1\nplatform: cisco_ios\nvendor: OldVendor\nowner: noc\n",
    );
    writeFileSync(
      join(folder, "enrich-r2.yaml"),
      "address: 127.0.0.1\nplatform: eos\n",
    );
    writeFileSync(
      join(folder, "enrich-frr.yaml"),
      "address: 127.0.0.1\nplatform: frr\n",
    );
    const folderRow = 'nav button[data-item=folder][data-path="Enrich"]';
    await until("the Enrich folder in the tree", () => exists(folderRow));
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the Enrich hosts");

    /** Fill in from the side panel's `button`; resolves at the review. */
    const fillIn = async (row, button, hosts) => {
      await clickOn(row);
      await showDetails(evaluate);
      if (button.startsWith("[data-host-")) {
        // The host's header holds it in its Run menu.
        await until("the side panel's Run menu", () =>
          exists(".side [data-menu-run]"),
        );
        await hostAction(evaluate, button.slice(1, -1));
      } else {
        await until("the side panel's Fill in button", () =>
          exists(`.side ${button}`),
        );
        await clickOn(`.side ${button}`);
      }
      const plan = await until("the fill-in pre-flight", () =>
        evaluate(`(() => {
          const d = document.querySelector("${dialog}[data-step=preflight]");
          return d && d.querySelector("[data-job-enrich-note]") && {
            hosts: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost).sort(),
            skipped: [...d.querySelectorAll("[data-job-skipped]")].map((r) => r.dataset.jobSkipped + " " + r.dataset.skipReason),
            saveable: !!d.querySelector("[data-save-job]"),
          };
        })()`),
      );
      if (json(plan.hosts) !== json(hosts))
        fail(`the fill-in pre-flight lists ${json(plan)}`);
      if (plan.saveable) fail("filling in offers to be saved as a job");
      await until("the fill-in's start enabled", () =>
        evaluate(
          `!document.querySelector("${dialog} [data-job=start]").disabled`,
        ),
      );
      await clickOn(`${dialog} [data-job=start]`);
      await until(
        "the fill-in finished",
        () => exists(`${dialog} [data-job=review]`),
        60000,
      );
      await clickOn(`${dialog} [data-job=review]`);
      await until("the review", () => exists(`${review}[data-step=preview]`));
      // A tab in the job tab's place (#73), not a dialog.
      await until(
        "the job tab replaced by the review",
        async () => !(await exists(JOB_TAB)),
      );
      const tabs = await evaluate(`({
        enrich: document.querySelectorAll("[data-tab-bar] [data-tab-view=enrich]").length,
        job: !!document.querySelector(${json(JOB_TAB)}),
        dialog: !!document.querySelector("[data-dialog=enrich]"),
      })`);
      if (tabs.enrich !== 1 || tabs.job || tabs.dialog)
        fail(`the review's tab: ${json(tabs)}`);
      return plan;
    };
    const rows = () =>
      evaluate(`Object.fromEntries([...document.querySelectorAll("${review} [data-enrich-host]")].map((r) => [
        r.dataset.enrichHost,
        {
          outcome: r.dataset.outcome,
          reason: r.querySelector("[data-enrich-reason]")?.textContent ?? "",
          changes: [...r.querySelectorAll("[data-enrich-change]")].map((c) => c.dataset.enrichChange + ":" + c.dataset.change),
          tick: !!r.querySelector("[data-enrich-replace]"),
        },
      ]))`);
    const report = () =>
      evaluate(
        `Object.fromEntries([...document.querySelectorAll("${review} [data-enrich-report]")].map((s) => [s.dataset.enrichReport, Number(s.dataset.count)]))`,
      );
    const closeReview = async (button) => {
      await clickOn(`${review} [data-enrich=${button}]`);
      await until(
        "the review's tab closed",
        async () => !(await exists("[data-tab-view=enrich]")),
      );
    };

    // Without NAPALM: every host fails, saying so.
    rmSync(fakeNapalm, { recursive: true, force: true });
    const plan = await fillIn(folderRow, "[data-folder-enrich]", [
      "Enrich/enrich-r1.yaml",
      "Enrich/enrich-r2.yaml",
    ]);
    if (json(plan.skipped) !== json(["Enrich/enrich-frr.yaml noNapalmDriver"]))
      fail(`the fill-in skips ${json(plan.skipped)}`);
    const without = await rows();
    for (const id of ["Enrich/enrich-r1.yaml", "Enrich/enrich-r2.yaml"])
      if (
        without[id]?.outcome !== "failed" ||
        !without[id].reason.includes("NAPALM is not installed")
      )
        fail(`without NAPALM, ${id}: ${json(without[id])}`);
    if (without["Enrich/enrich-frr.yaml"]?.outcome !== "skipped")
      fail(`the FRR host in the review: ${json(without)}`);
    if (
      !(await evaluate(
        `document.querySelector("${review} [data-enrich=apply]").disabled`,
      ))
    )
      fail("the review offers to fill in with nothing to fill in");
    await screenshot("enrich-without-napalm");
    step(
      "without NAPALM, filling in lists every host as failed, saying why, and skips FRR",
    );
    await closeReview("cancel");

    // With a stand-in NAPALM: new values and a typed one to replace.
    mkdirSync(fakeNapalm, { recursive: true });
    writeFileSync(join(fakeNapalm, "__init__.py"), FAKE_NAPALM);
    const before = readFileSync(r1File, "utf8");
    await fillIn(folderRow, "[data-folder-enrich]", [
      "Enrich/enrich-r1.yaml",
      "Enrich/enrich-r2.yaml",
    ]);
    const shown = await rows();
    const r1 = shown["Enrich/enrich-r1.yaml"];
    const r2 = shown["Enrich/enrich-r2.yaml"];
    if (
      json(r1?.changes) !==
        json([
          "vendor:replace",
          "model:new",
          "serial_number:new",
          "os_version:new",
        ]) ||
      !r1.tick
    )
      fail(`the review of enrich-r1: ${json(r1)}`);
    if (
      r2?.changes.length !== 4 ||
      r2.tick ||
      r2.changes.some((change) => !change.endsWith(":new"))
    )
      fail(`the review of enrich-r2: ${json(r2)}`);
    if (readFileSync(r1File, "utf8") !== before)
      fail("the review wrote to a host file before applying");
    await screenshot("enrich-review");
    step(
      "the review shows what is new and what would replace a typed value, writing nothing",
    );
    await clickOn(`${review} [data-enrich=apply]`);
    await until("the fill-in report", () =>
      exists(`${review}[data-step=report]`),
    );
    const counts = await report();
    if (
      json(counts) !== json({ filled: 2, unchanged: 0, skipped: 1, failed: 0 })
    )
      fail(`the fill-in report: ${json(counts)}`);
    const r1Text = readFileSync(r1File, "utf8");
    if (
      !r1Text.includes("vendor: OldVendor") ||
      !r1Text.includes("model: ios-smoke") ||
      !r1Text.includes(`serial_number: SN-ios-${DEVICE_PORT}`) ||
      !r1Text.includes("owner: noc") ||
      !/custom:\n {2}os_version: 1\.2\.3/.test(r1Text)
    )
      fail(`enrich-r1 after filling in: ${r1Text}`);
    const r2Text = readFileSync(join(folder, "enrich-r2.yaml"), "utf8");
    if (
      !r2Text.includes("vendor: Arista") ||
      !r2Text.includes("model: eos-smoke")
    )
      fail(`enrich-r2 after filling in: ${r2Text}`);
    await screenshot("enrich-report");
    step(
      "applying fills the empty fields (OS version as a custom field) and keeps the typed vendor",
    );
    await closeReview("close");

    // The host's own: ticked, the typed vendor is replaced.
    await expandFolder(evaluate, folderRow);
    const hostRow = 'nav [data-host="Enrich/enrich-r1.yaml"]';
    await until("enrich-r1 in the tree", () => exists(hostRow));
    await fillIn(hostRow, "[data-host-enrich]", ["Enrich/enrich-r1.yaml"]);
    const again = (await rows())["Enrich/enrich-r1.yaml"];
    if (json(again?.changes) !== json(["vendor:replace"]))
      fail(`the second review of enrich-r1: ${json(again)}`);
    await clickOn(`${review} [data-enrich-replace="Enrich/enrich-r1.yaml"]`);
    await clickOn(`${review} [data-enrich=apply]`);
    await until("the second report", () =>
      exists(`${review}[data-step=report]`),
    );
    if (!readFileSync(r1File, "utf8").includes("vendor: Cisco"))
      fail(`the ticked host kept its vendor: ${readFileSync(r1File, "utf8")}`);
    step("filling in one ticked host from its panel replaces its typed vendor");
    await closeReview("close");

    // The run stays reviewable from its tab, opened in the Jobs view.
    await openRun(evaluate);
    await until("the review action in the run's tab", () =>
      exists(`${RUN_TAB} [data-run-action=review]`),
    );
    await clickOn(`${RUN_TAB} [data-run-action=review]`);
    await until("the review from the run tab", () =>
      exists(`${review}[data-step=preview]`),
    );
    const later = await rows();
    if (later["Enrich/enrich-r1.yaml"]?.outcome !== "unchanged")
      fail(`the review from the run tab: ${json(later)}`);
    if (!(await exists("[data-tab-bar] [data-tab-view=run]")))
      fail("the run's tab closed when its review opened");
    step(
      "a kept fill-in run can be reviewed again from its tab, in a tab beside it",
    );
    await closeReview("cancel");
    await closeTabOf(evaluate, ".slot[data-view-slot=run]");
  } finally {
    rmSync(fakeNapalm, { recursive: true, force: true });
    rmSync(folder, { recursive: true, force: true });
  }
}

/** A Python 3.10 or newer of this machine ({ executable, version }), or null. */
function systemPython() {
  const told = process.env.SMOKE_PYTHON ? [[process.env.SMOKE_PYTHON]] : [];
  for (const [command, ...args] of [
    ...told,
    ["py", "-3"],
    ["python3"],
    ["python"],
  ]) {
    const done = spawnSync(
      command,
      [
        ...args,
        "-c",
        "import sys; print(sys.version_info >= (3, 10), '%d.%d' % sys.version_info[:2], sys.executable)",
      ],
      { encoding: "utf8", windowsHide: true },
    );
    if (done.status !== 0) continue;
    const [ok, version, ...executable] = done.stdout.trim().split(" ");
    if (ok === "True") return { executable: executable.join(" "), version };
  }
  return null;
}

/**
 * The Python environment (#51): off until set, the user's own interpreter
 * (stored, nothing installed, the missing package reported), then the app's
 * own environment in the smoke's data folder with no libraries (so no
 * network: only the wheel shipped beside the built app). Resolves to the
 * environment's interpreter, or null without a Python 3.10+ (then only the
 * "not found" message is checked).
 */
export async function pythonSetup({ evaluate, fillForm, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const clickIn = (scope, label) => clickButton(evaluate, label, scope);
  const shownStatus = () =>
    evaluate(`(() => {
      const status = document.querySelector("[data-python-status]");
      return status && {
        kind: status.dataset.pythonStatus,
        text: status.textContent.trim(),
        interpreter: document.querySelector("[data-python-interpreter]")?.textContent ?? null,
      };
    })()`);
  const untilStatus = (description, kind) =>
    until(description, async () => {
      const status = await shownStatus();
      return status?.kind === kind ? status : null;
    });
  const dialog = PYTHON_SETUP_TAB;
  const dialogStep = () =>
    evaluate(`document.querySelector(${json(dialog)})?.dataset.step ?? null`);
  const environment = join(appData, "python");

  await clickOn("[data-open-preferences]");
  const off = await untilStatus("Python off before it is set up", "notSet");
  if (
    !/Python features are off/.test(off.text) ||
    !/Preferences/.test(off.text)
  )
    fail(`the message while Python is not set: ${json(off)}`);
  step("Python features are off until set up, saying how to turn them on");

  const found = systemPython();
  if (!found) {
    await clickOn("[data-python=set-up]");
    const failed = await until("the setup without Python", async () =>
      (await dialogStep()) === "failed"
        ? evaluate(
            `document.querySelector("[data-python-setup-result=failed]").textContent`,
          )
        : null,
    );
    if (!/No Python was found/.test(failed))
      fail(`the setup without Python: ${failed}`);
    step("pythonSetup SKIPPED: no Python 3.10 or newer on this machine");
    await clickIn(dialog, "Close");
    return null;
  }

  // The user's own interpreter: stored, checked, nothing installed.
  await clickOn("[data-python=use-own]");
  await until("the interpreter field", () =>
    evaluate(`!!document.querySelector("[name=python-interpreter]")`),
  );
  await fillForm(
    { "python-interpreter": found.executable },
    "[data-python-form]",
  );
  // The app gives a Python 30 s to answer: its first start in a run can take
  // about that long on a busy Windows.
  const mine = await until(
    "the own interpreter checked",
    async () => {
      const status = await shownStatus();
      return status && status.kind !== "notSet" ? status : null;
    },
    40_000,
  );
  if (
    mine.kind === "problem" &&
    !/cannot import the app's package/.test(mine.text)
  )
    fail(`the own interpreter without the package: ${json(mine)}`);
  if (mine.interpreter !== found.executable)
    fail(`the own interpreter shown: ${json(mine)}`);
  step(
    `the own interpreter (Python ${found.version}) is stored and checked: ${mine.kind}`,
  );
  await screenshot("python-own-interpreter");
  await clickOn("[data-python=turn-off]");
  await untilStatus("Python off again", "notSet");

  // The app's own environment: nothing is installed before "Install". What
  // the tab says while it looks for a Python is gone in a moment, so it is
  // noted as it shows.
  await evaluate(`(() => {
    window.smokeLookingFor = null;
    window.smokeLooking = new MutationObserver(() => {
      const said = document.querySelector("[data-view=python-setup][data-step=finding] p");
      if (said) window.smokeLookingFor = said.textContent.trim();
    });
    window.smokeLooking.observe(document.body, { childList: true, subtree: true });
  })()`);
  await clickOn("[data-python=set-up]");
  // It tries one Python after the other, each with its 30 s.
  await until(
    "the setup offer",
    async () => (await dialogStep()) === "offer",
    75_000,
  );
  const lookedFor = await evaluate(`(() => {
    window.smokeLooking.disconnect();
    return window.smokeLookingFor;
  })()`);
  // The oldest Python the core takes: 3.12 in the app for Windows on ARM.
  if (!/^Looking for Python 3\.1[02] or newer…$/.test(lookedFor ?? ""))
    fail(`what the setup says it looks for: ${json(lookedFor)}`);
  // A tab (#73): Preferences stays open beside it, and asking again shows
  // the same tab where it was.
  if (await evaluate(`!!document.querySelector("[data-dialog=python-setup]")`))
    fail("the Python setup is still a dialog");
  await clickOn("[data-tab-bar] [data-tab-view=preferences]");
  await until("Preferences shown again", async () =>
    evaluate(
      `!!document.querySelector(".slot.view:not([hidden]) [data-python=set-up]")`,
    ),
  );
  await clickOn(".slot.view:not([hidden]) [data-python=set-up]");
  await until("the setup tab shown again", async () => {
    const tabs = await evaluate(
      `document.querySelectorAll("[data-tab-bar] [data-tab-view=python-setup]").length`,
    );
    if (tabs !== 1) fail(`Python setup tabs: ${tabs}`);
    return (await dialogStep()) === "offer";
  });
  step("the Python setup opens as one tab beside Preferences");
  const offer = await evaluate(`(() => ({
    base: document.querySelector("[data-python-base]").textContent,
    environment: document.querySelector("[data-python-environment]").textContent,
    libraries: [...document.querySelectorAll(${json(dialog + " input[type=checkbox]")})].map((box) => box.name),
  }))()`);
  if (offer.environment !== environment)
    fail(`the environment offered: ${json(offer)}`);
  const libraries = ["nornir", "netmiko", "scrapli", "napalm"];
  if (
    json(offer.libraries) !==
    json(libraries.map((library) => `python-library-${library}`))
  )
    fail(`the libraries offered: ${json(offer)}`);
  // No libraries, so no package index.
  const ticked = await evaluate(
    `[...document.querySelectorAll(${json(dialog + " input[type=checkbox]")})].map((box) => box.checked)`,
  );
  for (const [index, checked] of ticked.entries()) {
    if (checked)
      await mouseClickElement(
        evaluate,
        `document.querySelectorAll(${json(dialog + " input[type=checkbox]")})[${index}]`,
        `library box ${index}`,
      );
  }
  await clickOn("[data-python-setup=continue]");
  await until(
    "the confirmation",
    async () => (await dialogStep()) === "confirm",
  );
  const installs = await evaluate(
    `[...document.querySelectorAll("[data-python-install]")].map((item) => item.dataset.pythonInstall + " " + item.dataset.source)`,
  );
  if (installs.length !== 1 || !/^enodix-.*\.whl wheel$/.test(installs[0]))
    fail(`what the setup lists: ${json(installs)}`);
  if (existsSync(environment))
    fail("the environment exists before the setup was confirmed");
  step(`the setup lists ${json(installs)} and installed nothing yet`);
  await screenshot("python-setup-confirm");
  await clickOn("[data-python-setup=install]");
  const result = await until(
    "the environment set up",
    async () => {
      const at = await dialogStep();
      if (at === "failed")
        fail(
          `the setup failed: ${await evaluate(`document.querySelector("[data-python-setup-result]").textContent`)}`,
        );
      return at === "done"
        ? evaluate(
            `document.querySelector("[data-python-setup-result=done]").textContent`,
          )
        : null;
    },
    180000,
  );
  if (!/Python features are on/.test(result))
    fail(`the setup's result: ${result}`);
  await screenshot("python-setup-done");
  await clickIn(dialog, "Close");
  await clickOn("[data-open-preferences]");
  const ready = await untilStatus("Python ready", "ready");
  if (!ready.interpreter?.startsWith(environment))
    fail(`the environment's interpreter: ${json(ready)}`);
  step(`the app's environment was created: ${ready.interpreter}`);
  await closePreferences(evaluate);
  return ready.interpreter;
}

/** The Python choice survives a restart (the Preferences tab is open). */
export async function pythonAfterRestart({ evaluate, expected, step }) {
  if (!expected) return;
  const status = await until("the Python status after a restart", () =>
    evaluate(`(() => {
      const status = document.querySelector("[data-python-status]");
      return status && {
        kind: status.dataset.pythonStatus,
        interpreter: document.querySelector("[data-python-interpreter]")?.textContent ?? null,
      };
    })()`),
  );
  if (status.kind !== "ready" || status.interpreter !== expected)
    fail(`the Python choice after a restart: ${JSON.stringify(status)}`);
  step("the Python choice was kept across a restart");
}
