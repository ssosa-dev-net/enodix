// Areas of the end-to-end smoke test (scripts/smoke.mjs). Configuration checks.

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
  closeTabOf,
  closeUnsavedForm,
  fail,
  mouseClick,
  sendWaitingLogins,
  showSideView,
  until,
  workspace,
} from "./helpers.mjs";

/** Configuration checks (#710): a rule made in the window, what it finds in a
 * backup, the backup opened at the line, an exception, the rule off and gone. */
export async function configurationChecks({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const textOf = (selector) =>
    evaluate(
      `document.querySelector(${json(selector)})?.textContent.replace(/\\s+/g, " ").trim() ?? null`,
    );
  const fill = (selector, value, event = "input") =>
    evaluate(`(() => {
      const field = document.querySelector(${json(selector)});
      field.value = ${json(value)};
      field.dispatchEvent(new Event(${json(event)}, { bubbles: true }));
    })()`);
  const view = ".slot.view:not([hidden]) [data-view=checks]";
  const backups = "[data-side-view=backups] [data-backups-view]";
  const folder = join(workspace, "Checks");
  const rulesFile = join(workspace, "_checks.yaml");
  const host = "Checks/chk-r1.yaml";
  const rule = `${view} [data-check-rule="Interfaces"]`;
  const failed = `${rule} [data-check-host="${host}"][data-check-outcome=failed]`;

  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    "platform: ios\ncredential_profile: jobs-login\nenvironment: lab\n",
  );
  writeFileSync(
    join(folder, "chk-r1.yaml"),
    `address: 127.0.0.1\nport: ${DEVICE_PORT}\n`,
  );
  try {
    await until("the Checks folder in the tree", () =>
      exists('nav button[data-item=folder][data-path="Checks"]'),
    );
    // Written on disk, so its stored login waits for a yes (#343).
    await sendWaitingLogins(evaluate, "the Checks hosts");

    // A rule from an example, tried before there is a backup.
    await showSideView(evaluate, "backups");
    await clickOn(`${backups} [data-backups-checks]`);
    await until("no rules yet", () => exists(`${view} [data-checks-empty]`));
    await clickOn(`${view} [data-checks=new]`);
    await until("the examples", () => exists(`${view} [data-check-example]`));
    await screenshot("checks-examples");
    await clickOn(`${view} [data-check-example="NTP servers"]`);
    await until("the form", () => exists(`${view} [data-check-form]`));
    await screenshot("checks-example-form");
    await clickOn(`${view} [data-check=cancel]`);
    await clickOn(`${view} [data-checks=new]`);
    await until("the examples again", () =>
      exists(`${view} [data-checks=empty]`),
    );
    await clickOn(`${view} [data-checks=empty]`);
    await until("the empty form", () => exists(`${view} [data-check-form]`));
    await fill(`${view} [name=check-name]`, "Interfaces");
    await fill(`${view} [name=check-scope]`, "folder:Checks", "change");
    await clickOn(`${view} [name=check-platform-0][value=ios]`);
    await fill(`${view} [name=check-mustHave-0]`, "ntp server 10.0.0.1 *");
    await fill(`${view} [name=check-mustNotHave-0]`, "hostname *");
    await clickOn(`${view} [data-check=try]`);
    const tried = await until("what the rule finds", () =>
      textOf(`${view} [data-check-tried]`),
    );
    if (!tried.includes("it has no backup yet"))
      fail(`trying the rule found: ${json(tried)}`);
    if (existsSync(rulesFile)) fail("trying the rule saved it");
    await clickOn(`${view} [data-check=save]`);
    await until("the rule in the list", () => exists(rule));
    if (!readFileSync(rulesFile, "utf8").includes("must_not_have"))
      fail("the rule is not in _checks.yaml");
    step("a rule was tried without saving it, then saved in the workspace");

    // A backup, and what it says of the rule.
    await fill(`${backups} [name=backups-folder]`, "Checks", "change");
    await clickOn(`${backups} [data-backups-back-up]`);
    await until("the backup's pre-flight", () =>
      exists(`${JOB_TAB}[data-step=preflight] [data-job-host="${host}"]`),
    );
    await clickOn(`${JOB_TAB} [data-job=start]`);
    await until("the backup said what fails", () =>
      exists(`${JOB_TAB} [data-backup-checks="1"]`),
    );
    await screenshot("checks-after-a-backup");
    await clickOn(`${JOB_TAB} [data-open-checks]`);
    await until("the rule failed", async () =>
      ((await textOf(`${rule} [data-check-count=failed]`)) ?? "").startsWith(
        "1 failed",
      ),
    );
    await until("the backups view counts it", () =>
      exists(`${backups} [data-backups-fail="1"]`),
    );
    await clickOn(`${rule} [data-check-fold]`);
    await until("the host that fails", () => exists(failed));
    await screenshot("checks");
    const findings = await textOf(failed);
    for (const said of ["missing `ntp server 10.0.0.1 *`", "hostname"])
      if (!findings.includes(said)) fail(`the findings: ${json(findings)}`);
    step("the next backup was checked by itself and the host failed the rule");

    await clickOn(`${failed} [data-check-line]`);
    const history = `.slot.view:not([hidden]) [data-view=config-history][data-host="${host}"]`;
    const line = await until("the backup at the line", () =>
      textOf(`${history} [data-config-text]:not([hidden]) [data-config-line]`),
    );
    if (!line.startsWith("hostname ")) fail(`it opened at ${json(line)}`);
    await screenshot("checks-line");
    await closeTabOf(evaluate, history);
    await closeTabOf(evaluate, JOB_TAB);
    await clickOn("[data-tab-view=checks]");
    step("a finding opened the backup at its line");

    await clickOn(`${failed} [data-check-except]`);
    await fill(`${view} [name=check-exception-reason]`, "Lab only");
    await clickOn(`${view} [data-check=except]`);
    await until("the host as an exception", () =>
      exists(`${rule} [data-check-count=excepted]`),
    );
    if (!readFileSync(rulesFile, "utf8").includes("Lab only"))
      fail("the exception is not in _checks.yaml");
    await clickOn(`${rule} [name=check-on]`);
    await until("the rule off", async () =>
      readFileSync(rulesFile, "utf8").includes("enabled: false"),
    );
    step("a host was left out with a reason, and the rule turned off");

    // The form is not lost without a question, and Delete asks.
    await clickOn(`${rule} [data-check=edit]`);
    await until("the form again", () => exists(`${view} [data-check-form]`));
    await screenshot("checks-form");
    await clickOn(`${view} [data-check=cancel]`);
    await clickOn(`${rule} [data-check=delete]`);
    await until("the question", () =>
      exists("[role=dialog] form button.danger"),
    );
    await clickOn("[role=dialog] form button.danger");
    await until("no rules left", () => exists(`${view} [data-checks-empty]`));
    await clickOn(`${view} [data-checks=new]`);
    await until("the examples again", () =>
      exists(`${view} [data-checks=empty]`),
    );
    await clickOn(`${view} [data-checks=empty]`);
    await closeUnsavedForm(
      evaluate,
      "checks",
      "the form for a new configuration check",
      "check-name",
      "Not saved",
    );
    step("Delete asked first, and so did closing the tab over a form");
  } finally {
    rmSync(folder, { recursive: true, force: true });
    rmSync(rulesFile, { force: true });
  }
  await until(
    "the Checks folder gone",
    async () =>
      !(await exists('nav button[data-item=folder][data-path="Checks"]')),
  );
  await showSideView(evaluate, "hosts");
}
