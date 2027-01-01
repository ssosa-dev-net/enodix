// Areas of the end-to-end smoke test (scripts/smoke.mjs). Tables of results.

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
  RUN_TAB,
  closeTabOf,
  fail,
  mouseClick,
  sendWaitingProfile,
  showDetails,
  showSideView,
  until,
  workspace,
} from "./helpers.mjs";

/** What hosts answer to a show command, as one table (#712): typed short, one
 * of them without a template, sorted, filtered, and the text of a host from its row. */
export async function resultTables({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const fill = (selector, value, event = "input") =>
    evaluate(`(() => {
      const field = document.querySelector(${json(selector)});
      field.value = ${json(value)};
      field.dispatchEvent(new Event(${json(event)}, { bubbles: true }));
    })()`);
  const folder = join(workspace, "Tables");
  const folderRow = 'nav button[data-item=folder][data-path="Tables"]';
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  const table = `${RUN_TAB} [data-run-table="show ip interface brief"]`;
  /** The rows shown, each as its cells joined by a blank. */
  const rows = () =>
    evaluate(
      `[...document.querySelectorAll(${json(`${table} [data-table-row]`)})].map(
        (row) => [...row.children].map((cell) => cell.textContent.trim()).join(" "))`,
    );
  const untilRows = (what, wanted) =>
    until(what, async () => {
      const shown = await rows();
      if (json(shown) === json(wanted)) return true;
      throw new Error(json(shown));
    });

  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    `platform: ios\ncredential_profile: jobs-login\nport: ${DEVICE_PORT}\nenvironment: lab\n`,
  );
  for (const name of ["tbl-r1", "tbl-r2"])
    writeFileSync(join(folder, `${name}.yaml`), "address: 127.0.0.1\n");
  // Nobody has published templates for its platform.
  writeFileSync(
    join(folder, "tbl-r3.yaml"),
    "address: 127.0.0.1\nplatform: frr\n",
  );
  writeFileSync(
    snippetsFile,
    `${savedSnippets ?? ""}Table check: sh ip int brief\n`,
  );
  try {
    await showSideView(evaluate, "hosts");
    await until("the Tables folder in the tree", () => exists(folderRow));
    await sendWaitingProfile(evaluate, "jobs-login", [
      "Tables/tbl-r1.yaml",
      "Tables/tbl-r2.yaml",
      "Tables/tbl-r3.yaml",
    ]);
    await showSideView(evaluate, "snippets");
    await until("the snippet for the table", () =>
      exists('[data-snippet="Table check"]'),
    );
    await showSideView(evaluate, "hosts");

    await clickOn(folderRow);
    await showDetails(evaluate);
    await until("the folder's side panel", () =>
      exists(".side [data-folder-run-snippet]"),
    );
    await clickOn(".side [data-folder-run-snippet]");
    await until("the run-snippet tab", () =>
      exists(`${JOB_TAB}[data-step=snippet]`),
    );
    await fill(`${JOB_TAB} [name=job-snippet]`, "Table check", "change");
    await clickOn(`${JOB_TAB} [data-job=plan]`);
    await until("the pre-flight list", () =>
      exists(`${JOB_TAB}[data-step=preflight] [data-job-host]`),
    );
    await clickOn(`${JOB_TAB} [data-job=start]`);
    await until("the job done", () => exists(`${JOB_TAB} [data-job=table]`));
    await clickOn(`${JOB_TAB} [data-job=table]`);

    const up = (host, port, address) => `${host} ${port} ${address} up up`;
    const down = (host) =>
      `${host} GigabitEthernet10 unassigned administratively down down`;
    await untilRows("both hosts in one table", [
      down("tbl-r1"),
      up("tbl-r1", "GigabitEthernet2", "192.0.2.1"),
      down("tbl-r2"),
      up("tbl-r2", "GigabitEthernet2", "192.0.2.1"),
    ]);
    await screenshot("result-table");
    step("a command typed short became one table of both hosts");
    await until("the host without a template named under it", () =>
      evaluate(
        `document.querySelector(${json(`${table} [data-table-without]`)})?.textContent.replace(/\\s+/g, " ").includes("tbl-r3 there is no template for this command on its platform, frr") ?? false`,
      ),
    );
    step("a host whose platform has no template is named with the reason");

    await clickOn(`${table} [data-table-sort=interface]`);
    await untilRows("the ports in their order", [
      up("tbl-r1", "GigabitEthernet2", "192.0.2.1"),
      up("tbl-r2", "GigabitEthernet2", "192.0.2.1"),
      down("tbl-r1"),
      down("tbl-r2"),
    ]);
    await fill(`${table} [name=run-table-filter]`, "r2 192.0");
    await untilRows("the row filtered for", [
      up("tbl-r2", "GigabitEthernet2", "192.0.2.1"),
    ]);
    step("the table was sorted and filtered");

    await clickOn(`${table} [data-table-row="Tables/tbl-r2.yaml"] button`);
    await until("the text of the row's host", () =>
      evaluate(
        `document.querySelector(${json(`${RUN_TAB} [data-run-output="Tables/tbl-r2.yaml"]`)})?.textContent.includes("sh ip int brief") ?? false`,
      ),
    );
    if (await exists(table)) fail("the table is shown beside the text");
    await clickOn(`${RUN_TAB} [data-run-action=table]`);
    await until("the table again", () => exists(table));
    step("a row opened its host's text, and the table came back");
    await closeTabOf(evaluate, `${RUN_TAB} [data-run-table]`);
  } finally {
    rmSync(folder, { recursive: true, force: true });
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
  await until("the Tables folder gone", async () => !(await exists(folderRow)));
}
