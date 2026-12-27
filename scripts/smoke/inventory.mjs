// Areas of the end-to-end smoke test (scripts/smoke.mjs). The inventory: search and filter, live reload, editing hosts and folders,
// a selection of several hosts, several workspaces.

import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CREDENTIALS,
  CTRL,
  HOST_EDITOR,
  JOB_TAB,
  PASSWORD,
  SHIFT,
  SHOWN_SESSION,
  SSH_PORT,
  USERNAME,
  appData,
  checkContrast,
  checkOpenFolderQuestion,
  chooseEntry,
  clickButton,
  closeHostEditor,
  closeTabOf,
  closeUnsavedForm,
  connectWindow,
  editHostField,
  entriesBelow,
  expandFolder,
  fail,
  invokeShell,
  mouseClick,
  moveToNewWindow,
  openHostEditor,
  otherThingsFolder,
  reachable,
  saveHostEdits,
  showDetails,
  showSideView,
  tabsIn,
  unsavedCount,
  until,
  userData,
  windowOpen,
  workspace,
  clickEntry,
} from "./helpers.mjs";

/**
 * A selection of several hosts (#110), in the Jobs folder `jobs` leaves
 * (jobs-r1 trusted with its profile, jobs-odd of an unknown platform,
 * jobs-telnet): Ctrl+click and Shift+click with the mouse, the count and
 * its clear button, Escape, the details sheet closing, the context menu's
 * six job entries and nothing else, a snippet job on exactly the
 * selected hosts that runs (and is not saveable), a right-click outside
 * the selection, Ctrl on a folder, a drag, Shift+click under the filter
 * field, and selected hosts deleted on disk leaving the selection.
 */
export async function hostSelection({
  evaluate,
  devtools,
  fillForm,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector, options) =>
    mouseClick(evaluate, selector, options);
  const dialog = JOB_TAB;
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const r1 = "Jobs/jobs-r1.yaml";
  const odd = "Jobs/jobs-odd.yaml";
  const telnet = "Jobs/jobs-telnet.yaml";
  const fileOf = (id) => join(workspace, ...id.split("/"));
  const originals = Object.fromEntries(
    [odd, telnet].map((id) => [id, readFileSync(fileOf(id), "utf8")]),
  );
  const row = (id) => `nav button[data-host=${json(id)}]`;
  const folderRow = 'nav button[data-item=folder][data-path="Jobs"]';
  const menu = "[role=menu]";
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  /** The hosts marked selected, in the order the tree shows them. */
  const chosen = () =>
    evaluate(
      `[...document.querySelectorAll("nav button[data-host][aria-pressed=true]")].map((b) => b.dataset.host)`,
    );
  /** The count the Hosts view shows, or null when it shows none. */
  const count = () =>
    evaluate(
      `document.querySelector("[data-selection]")?.dataset.selection ?? null`,
    );
  const selectionIs = async (ids, shown, what) => {
    await until(
      what,
      async () =>
        json(await chosen()) === json(ids) && (await count()) === shown,
    );
  };
  const entries = () =>
    evaluate(
      `[...document.querySelectorAll(${json(`${menu} [data-menu]`)})].map((b) => b.dataset.menu)`,
    );
  const key = async (spec) => {
    await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...spec });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...spec });
  };
  const escape = { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 };
  const filterWords = (words) =>
    evaluate(`(() => {
      const input = document.querySelector("input[name=host-filter]");
      input.value = ${json(words)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  /** Selects `first` alone, then adds `more` with Ctrl held. */
  const pick = async (first, ...more) => {
    await clickOn(row(first));
    for (const id of more) await clickOn(row(id), { modifiers: CTRL });
  };

  // Words for the filter field to find jobs-odd and jobs-telnet only, and
  // the snippet; written first, so that no reload of half-written files
  // takes a row away under the mouse later.
  for (const id of [odd, telnet])
    writeFileSync(fileOf(id), `${originals[id]}custom:\n  pick: zebrafish\n`);
  writeFileSync(
    snippetsFile,
    `${savedSnippets ?? ""}Selection check: show hostname\n`,
  );
  try {
    await showSideView(evaluate, "snippets");
    await until("the selection's snippet", () =>
      exists('[data-snippet="Selection check"]'),
    );
    await showSideView(evaluate, "hosts");
    await until("the Jobs folder in the tree", () => exists(folderRow));
    await expandFolder(evaluate, folderRow);
    await until("the Jobs hosts", () => exists(row(telnet)));
    await filterWords("zebrafish");
    await until(
      "the filter field showing jobs-odd and jobs-telnet only",
      async () =>
        (await exists(row(odd))) &&
        (await exists(row(telnet))) &&
        !(await exists(row(r1))),
    );
    await filterWords("");
    await until("every host back", () => exists(row(r1)));
    const order = await evaluate(
      `[...document.querySelectorAll('nav button[data-host^="Jobs/"]')].map((b) => b.dataset.host)`,
    );
    if (json(order) !== json([odd, r1, telnet]))
      fail(`the Jobs folder shows ${json(order)}`);

    // Ctrl+click adds and takes out; the count shows; the details sheet,
    // which follows one item, closes.
    await clickOn(row(r1));
    await showDetails(evaluate);
    await clickOn(row(odd), { modifiers: CTRL });
    await selectionIs([odd, r1], "2", "jobs-odd and jobs-r1 selected");
    await until(
      "the details sheet closed",
      async () => !(await exists("[data-details-sheet]")),
    );
    await clickOn(row(telnet), { modifiers: CTRL });
    await selectionIs([odd, r1, telnet], "3", "three hosts selected");
    await clickOn(row(telnet), { modifiers: CTRL });
    await selectionIs([odd, r1], "2", "jobs-telnet taken out again");
    await screenshot("host-selection");
    step(
      "Ctrl+click added hosts to the selection and took one out; the Hosts view counted them and the details sheet closed",
    );

    // The menu on a selected row: the seven job entries, nothing else.
    await clickOn(row(r1), { button: "right" });
    await until("the selection's menu", () =>
      exists(`${menu}[data-menu-hosts="2"]`),
    );
    const offered = await entries();
    if (
      json(offered) !==
      json([
        "connect-all",
        "run-snippet",
        "back-up",
        "more-jobs",
        "edit-setting",
        "move",
        "delete",
      ])
    )
      fail(`the menu on two hosts offers ${json(offered)}`);
    if (json(await chosen()) !== json([odd, r1]))
      fail("the right-click changed the selection");
    await screenshot("host-selection-menu");
    step(
      "the context menu on a selected row offered Connect, the jobs, Edit setting, Move to and Delete",
    );

    // Edit setting, Move to and Delete on the selection (#147): each asks
    // first, naming what it will touch, and Cancel writes nothing.
    const asking = "[role=dialog][aria-modal=true]";
    const cancelDialog = () =>
      evaluate(
        `document.querySelector(${json(`${asking} .actions button[type=button]`)}).click()`,
      );
    const beforeAsking = Object.fromEntries(
      [odd, r1].map((id) => [id, readFileSync(fileOf(id), "utf8")]),
    );
    await clickOn(`${menu} [data-menu=edit-setting]`);
    await until("the edit-setting dialog", () =>
      exists(`${asking} [name=setting]`),
    );
    await evaluate(`(() => {
      const form = document.querySelector(${json(`${asking} form`)});
      const select = form.querySelector("[name=setting]");
      select.value = "port";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      const input = form.querySelector("[name=value]");
      input.value = "2299";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      form.requestSubmit();
    })()`);
    await until("the list of files the setting would change", () =>
      exists(`${asking} [data-dialog-list]`),
    );
    const files = await evaluate(
      `[...document.querySelectorAll(${json(`${asking} [data-dialog-list] li`)})].map((li) => li.textContent)`,
    );
    if (json(files) !== json([odd, r1]))
      fail(`the setting would change ${json(files)}`);
    await cancelDialog();
    await until("the dialog closed", async () => !(await exists(asking)));
    for (const id of [odd, r1])
      if (readFileSync(fileOf(id), "utf8") !== beforeAsking[id])
        fail(`Cancel left ${id} written`);

    await clickOn(row(r1), { button: "right" });
    await until("the selection's menu again", () =>
      exists(`${menu}[data-menu-hosts="2"]`),
    );
    await clickOn(`${menu} [data-menu=delete]`);
    await until("the delete dialog", () =>
      exists(`${asking} [data-dialog-list]`),
    );
    const deleting = await evaluate(
      `document.querySelector(${json(`${asking} h2`)}).textContent`,
    );
    if (deleting !== "Delete 2 hosts")
      fail(`the delete dialog says ${deleting}`);
    await cancelDialog();
    await until("the dialog closed", async () => !(await exists(asking)));
    for (const id of [odd, r1])
      if (!existsSync(fileOf(id))) fail(`Cancel deleted ${id}`);

    await clickOn(row(r1), { button: "right" });
    await until("the selection's menu once more", () =>
      exists(`${menu}[data-menu-hosts="2"]`),
    );
    await clickOn(`${menu} [data-menu=move]`);
    await until("the move dialog", () => exists(`${asking} [name=folder]`));
    await cancelDialog();
    await until("the dialog closed", async () => !(await exists(asking)));
    if (json(await chosen()) !== json([odd, r1]))
      fail("the dialogs changed the selection");
    step(
      "Edit setting listed the two files it would change, Delete named the count of 2 hosts and Move to opened; Cancel left every file and the selection as they were",
    );

    // Run snippet… on exactly those two: one runs, the other is skipped.
    await clickOn(row(r1), { button: "right" });
    await until("the selection's menu for the job", () =>
      exists(`${menu}[data-menu-hosts="2"]`),
    );
    await clickOn(`${menu} [data-menu=run-snippet]`);
    await until("the run-snippet tab", () => atStep("snippet"));
    const title = await evaluate(
      `[...document.querySelectorAll("[data-tab-view=job]")].map((t) => t.textContent.trim()).join(" | ")`,
    );
    if (!title.includes("Snippet on 2 hosts"))
      fail(`the job tab is called ${json(title)}`);
    await evaluate(`(() => {
      const select = document.querySelector("${dialog} [name=job-snippet]");
      select.value = "Selection check";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await clickOn(`${dialog} [data-job=plan]`);
    await until("the pre-flight list", () => atStep("preflight"));
    const plan = await evaluate(`(() => {
      const d = document.querySelector("${dialog}");
      return {
        runs: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost),
        skipped: Object.fromEntries([...d.querySelectorAll("[data-job-skipped]")].map(
          (r) => [r.dataset.jobSkipped, r.dataset.skipReason])),
        saveable: !!d.querySelector("[data-save-job=open]:not(:disabled)"),
      };
    })()`);
    if (json(plan.runs) !== json([r1]))
      fail(`the job on the selection would run on ${json(plan.runs)}`);
    if (json(plan.skipped) !== json({ [odd]: "noPlatform" }))
      fail(`the job on the selection skips ${json(plan.skipped)}`);
    if (plan.saveable) fail("a job on two hosts can be saved as a job");
    await clickOn(`${dialog} [name=job-confirm-production]`);
    await until("the start button enabled", () =>
      evaluate(
        `!document.querySelector("${dialog} [data-job=start]").disabled`,
      ),
    );
    await clickOn(`${dialog} [data-job=start]`);
    await until("the job on the selection finished", () =>
      exists(`${dialog} [data-job-progress][data-finished]`),
    );
    const result = await evaluate(`(() => {
      const row = document.querySelector('${dialog} [data-job-result="${r1}"]');
      return { state: row?.dataset.hostState, output: row?.querySelector("[data-job-output]")?.textContent ?? "" };
    })()`);
    if (
      result.state !== "done" ||
      !result.output.includes("lab-r1# show hostname")
    )
      fail(`the job on the selection ended ${json(result)}`);
    await clickOn(`${dialog} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(dialog)));
    if ((await count()) !== "2") fail("the job ended the selection");
    step(
      "Run snippet… on the two selected hosts planned exactly those (one skipped for its platform), ran on the other and cannot be saved as a job",
    );

    // The clear button, then a Shift+click range and Escape.
    await clickOn("[data-selection-clear]");
    await selectionIs([], null, "the selection cleared");
    await clickOn(row(odd));
    await clickOn(row(telnet), { modifiers: SHIFT });
    await selectionIs([odd, r1, telnet], "3", "the range selected");
    await key(escape);
    await selectionIs([], null, "the selection cleared by Escape");
    step(
      "the clear button ended the selection; Shift+click selected the hosts between; Escape in the tree cleared them",
    );

    // A right-click outside the selection selects that row alone, with
    // its own menu.
    await pick(odd, r1);
    await clickOn(row(telnet), { button: "right" });
    await selectionIs([telnet], null, "jobs-telnet selected alone");
    const own = await entries();
    if (!own.includes("connect") || (await exists(`${menu}[data-menu-hosts]`)))
      fail(`a row outside the selection got the menu ${json(own)}`);
    await key(escape);
    await until("the menu closed", async () => !(await exists(menu)));
    step("a right-click outside the selection selected that row alone");

    // Ctrl on a folder is a plain click; a drag ends the selection and
    // moves nothing (dropped back on its own folder).
    await pick(odd, r1);
    await clickOn(folderRow, { modifiers: CTRL });
    await selectionIs([], null, "the folder selected instead");
    if (
      !(await evaluate(
        `document.querySelector(${json(folderRow)}).classList.contains("selected")`,
      ))
    )
      fail("Ctrl+click on a folder did not select it");
    await expandFolder(evaluate, folderRow);
    await pick(odd, r1);
    const from = await reachable(evaluate, row(r1));
    const send = (type, at, extra = {}) =>
      devtools.send("Input.dispatchMouseEvent", {
        type,
        x: at.x,
        y: at.y,
        button: "left",
        ...extra,
      });
    await send("mousePressed", from, { clickCount: 1 });
    for (let i = 1; i <= 5; i++) {
      await send(
        "mouseMoved",
        { x: from.x + i * 8, y: from.y },
        { buttons: 1 },
      );
    }
    await send(
      "mouseReleased",
      { x: from.x + 40, y: from.y },
      { clickCount: 1 },
    );
    await selectionIs([], null, "the drag ended the selection");
    if (!existsSync(fileOf(r1))) fail("the drag moved jobs-r1");
    step(
      "Ctrl+click on a folder selected the folder alone; a drag ended the selection",
    );

    // Under the filter field, Shift+click selects only the hosts shown.
    await filterWords("zebrafish");
    await until(
      "the filter showing jobs-odd and jobs-telnet only",
      async () =>
        (await exists(row(odd))) &&
        (await exists(row(telnet))) &&
        !(await exists(row(r1))),
    );
    await clickOn(row(odd));
    await clickOn(row(telnet), { modifiers: SHIFT });
    await selectionIs([odd, telnet], "2", "the shown range selected");
    await filterWords("");
    await until("every host back", () => exists(row(r1)));
    await selectionIs([odd, telnet], "2", "the selection kept");
    step(
      "under the filter field, Shift+click selected only the hosts it shows",
    );

    // Selected hosts deleted on disk leave the selection.
    await clickOn(row(odd));
    await clickOn(row(telnet), { modifiers: SHIFT });
    await selectionIs([odd, r1, telnet], "3", "all three selected");
    rmSync(fileOf(telnet));
    await selectionIs([odd, r1], "2", "jobs-telnet gone from the selection");
    if (await exists(row(telnet))) fail("the deleted host is still shown");
    rmSync(fileOf(odd));
    await selectionIs([r1], null, "jobs-r1 left selected alone");
    await screenshot("host-selection-reload");
    step(
      "selected hosts deleted on disk left the selection (the last one stays selected alone)",
    );
  } finally {
    for (const [id, text] of Object.entries(originals))
      writeFileSync(fileOf(id), text);
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
  await until(
    "jobs-odd and jobs-telnet back",
    async () => (await exists(row(odd))) && (await exists(row(telnet))),
  );
}

/**
 * Multiple workspaces: the switcher lists the known ones; a new empty
 * workspace is created in a folder that does not exist yet (each workspace
 * gets its own identifier file); switching with a live session asks, and
 * "keep" leaves the session in its tab with its own role; switching back
 * by typing in the switcher; "close" closes the session; removing a
 * workspace from the list leaves its folder, and it can be added again as
 * an existing folder; creating over a non-empty folder is refused. Ends
 * with the smoke workspace open again.
 */
export async function workspaces({
  evaluate,
  fillForm,
  doubleClick,
  text,
  status,
  screen,
  devtools,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const openName = () => text("[data-workspace-menu] span");
  const second = join(userData, "customers", "customer-b");
  const idOf = (folder) =>
    readFileSync(join(folder, "_workspace.yaml"), "utf8").match(
      /^id: (\S+)$/m,
    )?.[1];
  const known = () =>
    evaluate(`[...document.querySelectorAll("[data-workspace]")].map(
      (row) => row.dataset.workspace + (row.dataset.workspaceOpen === undefined ? "" : " (open)"),
    )`);
  const openSwitcher = async () => {
    await chooseEntry(evaluate, "[data-workspace-menu]", "workspaces");
    await until("the workspace switcher", () =>
      exists("[data-dialog=workspaces] [data-workspace]"),
    );
  };
  const escape = { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 };

  // A live session to a host of the smoke workspace, with its role.
  writeFileSync(
    join(workspace, "ws-r1.yaml"),
    `address: 127.0.0.1\nport: ${SSH_PORT}\nrole: lab_router\n`,
  );
  const hostButton = '[data-host="ws-r1.yaml"]';
  await until("the host in the tree", () => exists(hostButton));
  await doubleClick(hostButton);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("ws-r1"),
  );
  await fillForm({ username: USERNAME, password: PASSWORD });
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );
  const tab = await evaluate(
    `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
  );
  const slot = `.slot[data-tab="${tab}"]`;
  // A second one, moved to a session window (#88): switching treats it
  // as those of the main window.
  writeFileSync(
    join(workspace, "ws-r2.yaml"),
    `address: 127.0.0.1\nport: ${SSH_PORT}\n`,
  );
  const secondHost = '[data-host="ws-r2.yaml"]';
  await until("the second host in the tree", () => exists(secondHost));
  await doubleClick(secondHost);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("ws-r2"),
  );
  await fillForm({ username: USERNAME, password: PASSWORD });
  await until(
    "the second Connected status",
    async () => (await status()) === "Connected",
  );
  const away = await moveToNewWindow(evaluate, "ws-r2");
  away.devtools.close();
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${tab}"]`);
  await until("ws-r1 shown again", () => exists(`${slot}[data-active]`));
  const sessionRole = () =>
    evaluate(
      `document.querySelector(${json(slot + " .session header [data-role-icon]")})?.dataset.roleIcon ?? null`,
    );

  // The switcher lists the open workspace; an identifier file was given to
  // it when it opened.
  await openSwitcher();
  if (json(await known()) !== json([`${workspace} (open)`])) {
    fail(`the switcher lists ${json(await known())}`);
  }
  if (!idOf(workspace)) fail("the smoke workspace has no identifier file");
  await screenshot("workspace-switcher");

  // A new workspace in a folder that is not there yet: the live session
  // is asked about first, and kept.
  await fillForm(
    { "workspace-folder": second },
    "[data-workspace-form=create]",
  );
  await until("the keep-or-close question", () =>
    exists("[data-confirm-switch]"),
  );
  // Earlier parts left sessions to its hosts open too; one is in a
  // session window (#88).
  if (
    !/\d+ sessions? to hosts of smoke-workspace[\s\S]*\(1 in session windows\)/.test(
      await text("[data-confirm-switch]"),
    )
  ) {
    fail(`the question says: ${await text("[data-confirm-switch]")}`);
  }
  await screenshot("workspace-switch-question");
  await clickOn("[data-switch=keep]");
  await until(
    "the new workspace open",
    async () => (await openName()) === "customer-b",
  );
  if (await exists("[data-dialog=workspaces]")) {
    fail("the switcher stayed open after switching");
  }
  if (!idOf(second) || idOf(second) === idOf(workspace)) {
    fail(`identifiers: ${idOf(second)} and ${idOf(workspace)}`);
  }
  if (await exists("nav [data-host]")) fail("the new workspace is not empty");
  // An empty workspace says how to add a host, and offers the ways.
  await until("the empty workspace's offer", () =>
    exists("[data-side-view=hosts] [data-hosts-empty]"),
  );
  for (const way of [
    "[data-hosts-empty-add=host]",
    "[data-hosts-empty-import]",
  ]) {
    if (!(await exists(`[data-hosts-empty] ${way}`))) {
      fail(`the empty workspace does not offer ${way}`);
    }
  }
  await screenshot("empty-workspace");
  await clickOn("[data-hosts-empty-add=host]");
  await until("the new host form", () =>
    exists("[role=dialog] input[name=name]"),
  );
  // A first host as other tools write it: a port after the address is
  // refused with where the port goes; no name is said plainly (#116).
  await fillForm(
    { name: "edge1", address: "10.0.0.1:2222" },
    "[role=dialog] form",
  );
  await until("the address refused", async () =>
    (await text("[role=dialog] [role=alert]")).includes(
      "write the address without the port (10.0.0.1), then set Port to 2222",
    ),
  );
  await fillForm({ name: " ", address: "10.0.0.1" }, "[role=dialog] form");
  await until(
    "the empty name refused",
    async () =>
      (await text("[role=dialog] [role=alert]")) === "the name is empty",
  );
  if (existsSync(join(second, "edge1.yaml"))) {
    fail("a refused new host was written");
  }
  await clickButton(evaluate, "Cancel", "[role=dialog]");
  await until(
    "the new host form closed",
    async () => !(await exists("[role=dialog] input[name=name]")),
  );
  if (!(await exists(slot))) fail("the kept session's tab is gone");
  if ((await text(`${slot} [role=status]`)) !== "Connected") {
    fail(`the kept session is ${await text(`${slot} [role=status]`)}`);
  }
  // Its host's role comes from its own workspace, which defines it.
  if ((await sessionRole()) !== "router") {
    fail(`the kept session's role icon is ${await sessionRole()}`);
  }
  const keptAway = await connectWindow(away.label);
  const keptThere = await tabsIn(keptAway.evaluate);
  keptAway.devtools.close();
  if (
    !keptThere.some(
      (each) => each.name === "ws-r2" && each.state === "connected",
    )
  )
    fail(`the kept session window shows ${JSON.stringify(keptThere)}`);
  step(
    "a new empty workspace was created and opened; the live sessions were kept, one in a session window",
  );

  // A form with something typed is asked about before the switch (#683).
  await showSideView(evaluate, "credentials");
  await mouseClick(evaluate, `${CREDENTIALS} [data-profile-new]`);
  const profileName = `${CREDENTIALS} [name=profile-name]`;
  await until("the new profile form", () => exists(profileName));
  await evaluate(`(() => {
    const field = document.querySelector(${json(profileName)});
    field.value = "not-saved";
    field.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  // Its button is in the Hosts view.
  await evaluate(
    `window.dispatchEvent(new KeyboardEvent("keydown", { key: "O", code: "KeyO", ctrlKey: true, shiftKey: true, bubbles: true }))`,
  );
  await until("the workspace switcher", () =>
    exists("[data-dialog=workspaces] [data-workspace]"),
  );
  await clickOn(`[data-workspace=${json(workspace)}]`);
  await until("the question about the form", () =>
    exists("[data-confirm-switch][data-switch-forms='1']"),
  );
  await screenshot("workspace-switch-unsaved-form");
  await clickOn("[data-switch=cancel]");
  await until(
    "the question answered",
    async () => !(await exists("[data-confirm-switch]")),
  );
  // The switcher is still there, to pick another or none. The name itself is
  // in the Hosts view, not shown now.
  if (!(await known()).includes(`${second} (open)`)) {
    fail(`Cancel switched workspace: ${json(await known())}`);
  }
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...escape });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...escape });
  await until(
    "the switcher closed",
    async () => !(await exists("[data-dialog=workspaces]")),
  );
  if (
    (await evaluate(`document.querySelector(${json(profileName)})?.value`)) !==
    "not-saved"
  )
    fail("Cancel dropped what was typed in the profile form");
  await clickButton(evaluate, "Cancel", CREDENTIALS);
  await until(
    "the profile form closed",
    async () => !(await exists(profileName)),
  );
  await showSideView(evaluate, "hosts");
  step("switching asked about a profile form with something typed first");

  // Back by typing in the switcher: nothing of customer-b is open, so
  // nothing is asked.
  await openSwitcher();
  if (json(await known()) !== json([`${second} (open)`, workspace])) {
    fail(`the switcher lists ${json(await known())}`);
  }
  await evaluate(`(() => {
    const input = document.querySelector("[name=workspace-query]");
    input.value = "smoke-work";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await until(
    "only the smoke workspace listed",
    async () => json(await known()) === json([workspace]),
  );
  await devtools.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    key: "Enter",
    code: "Enter",
    windowsVirtualKeyCode: 13,
  });
  await until(
    "the smoke workspace open again",
    async () => (await openName()) === "smoke-workspace",
  );
  if (await exists("[data-confirm-switch]")) {
    fail("switching asked with no session of the open workspace live");
  }
  if (!(await exists(slot))) fail("the kept session's tab is gone");
  step("the switcher switched back on Enter, without asking");

  // Leaving again, closing the session this time. The login form open for
  // one of its hosts closes too (#518): the other workspace can have a host
  // of that name, for another device. A notice says so.
  await doubleClick(hostButton);
  await until("the login form", async () =>
    (await text("main h2")).includes("ws-r1"),
  );
  await openSwitcher();
  await clickOn(`[data-workspace=${json(second)}]`);
  await until("the keep-or-close question", () =>
    exists("[data-confirm-switch]"),
  );
  await clickOn("[data-switch=close]");
  await until(
    "customer-b open",
    async () => (await openName()) === "customer-b",
  );
  await until("the session's tab closed", async () => !(await exists(slot)));
  await until(
    "the session window closed with its session",
    async () => !(await windowOpen(away.label)),
  );
  const closed = await until("what closed with the workspace", () =>
    text("[data-left-behind]"),
  );
  if (
    !closed.includes("smoke-workspace") ||
    !closed.includes("the login form of ws-r1")
  )
    fail(`the notice of what closed says: ${closed}`);
  if ((await text("main h2"))?.includes("ws-r1"))
    fail("the login form of the workspace left stayed open");
  await screenshot("workspace-left-behind");
  await clickOn("[data-left-behind-dismiss]");
  await until(
    "the notice gone",
    async () => !(await exists("[data-left-behind]")),
  );
  step(
    "switching with live sessions closed them when asked to, the session window's too, and the login form of one of its hosts, as a notice said",
  );

  // A folder of other things typed in the switcher is asked about first
  // (#131): Escape cancels the question, not the switcher, and nothing is
  // written; then answered yes it becomes a workspace, its one file
  // written, and it opens.
  const documents = otherThingsFolder();
  const documentsBefore = entriesBelow(documents);
  await openSwitcher();
  await fillForm(
    { "workspace-folder": documents },
    "[data-workspace-form=add]",
  );
  await until("the question about a folder of other things", () =>
    exists("[data-confirm-open-folder] [data-confirm-folder=cancel]"),
  );
  await checkOpenFolderQuestion(evaluate, text, documents);
  if (json(entriesBelow(documents)) !== json(documentsBefore))
    fail("the folder was written into before the answer");
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...escape });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...escape });
  await until(
    "the question gone",
    async () => !(await exists("[data-confirm-open-folder]")),
  );
  if (!(await exists("[data-dialog=workspaces]")))
    fail("Escape on the question closed the switcher");
  if ((await openName()) !== "customer-b")
    fail(`after Cancel the open workspace is ${await openName()}`);
  await sleep(500);
  if (json(entriesBelow(documents)) !== json(documentsBefore))
    fail("the folder was written into after Cancel");
  await clickOn("[data-workspace-form=add] button[type=submit]");
  await until("the question again", () =>
    exists("[data-confirm-open-folder] [data-confirm-folder=open]"),
  );
  await clickOn("[data-confirm-folder=open]");
  await until(
    "the folder open as a workspace",
    async () => (await openName()) === "documents",
  );
  if (!idOf(documents)) fail("the folder made a workspace has no identifier");
  const written = Object.keys(entriesBelow(documents)).filter(
    (path) => !(path in documentsBefore),
  );
  if (json(written) !== json([join(documents, "_workspace.yaml")]))
    fail(`making the folder a workspace wrote ${json(written)}`);
  // Back to customer-b, and the folder off the list.
  await openSwitcher();
  await clickOn(`[data-workspace=${json(second)}]`);
  await until(
    "customer-b open again",
    async () => (await openName()) === "customer-b",
  );
  await openSwitcher();
  await clickOn(`[data-workspace=${json(documents)}] [data-workspace-remove]`);
  await until(
    "the folder off the list",
    async () => json(await known()) === json([`${second} (open)`, workspace]),
  );
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...escape });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...escape });
  await until(
    "the switcher closed",
    async () => !(await exists("[data-dialog=workspaces]")),
  );
  step(
    "a folder of other things typed in the switcher is asked about (Escape cancels it, nothing written), and made a workspace on yes",
  );

  // A copy of the smoke workspace, its identifier with it (#93): its folder
  // is not the one the stored profiles were approved for, so a card asks;
  // "Use them here" approves it.
  const copy = join(userData, "customers", "copy-of-smoke");
  mkdirSync(copy, { recursive: true });
  cpSync(join(workspace, "_workspace.yaml"), join(copy, "_workspace.yaml"));
  writeFileSync(
    join(copy, "copied-r1.yaml"),
    `address: 127.0.0.1\nport: ${SSH_PORT}\ncredential_profile: lab-login\n`,
  );
  await openSwitcher();
  await fillForm({ "workspace-folder": copy }, "[data-workspace-form=add]");
  await until(
    "the copy open",
    async () => (await openName()) === "copy-of-smoke",
  );
  const approval = await until("the folder approval card", () =>
    text("[data-folder-approval]"),
  );
  if (!approval.includes(idOf(workspace)))
    fail(`the folder approval card says: ${approval}`);
  if (
    !(await text("[data-folder-approval-folders]")).includes("smoke-workspace")
  )
    fail("the card does not name the folder the profiles were approved for");
  const access = async () =>
    (await invokeShell(evaluate, "workspace_folder_access"))?.kind;
  if ((await access()) !== "unapproved") fail("the copy may use the profiles");
  await screenshot("folder-approval");
  await clickOn("[data-folder-approval-action=approve]");
  await until(
    "the card gone",
    async () => !(await exists("[data-folder-approval]")),
  );
  if ((await access()) !== "approved")
    fail("the copy's folder was not approved");
  await openSwitcher();
  await clickOn(`[data-workspace=${json(second)}]`);
  await until(
    "customer-b open after the copy",
    async () => (await openName()) === "customer-b",
  );
  await openSwitcher();
  await clickOn(`[data-workspace=${json(copy)}] [data-workspace-remove]`);
  await until(
    "the copy off the list",
    async () => json(await known()) === json([`${second} (open)`, workspace]),
  );
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...escape });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...escape });
  await until(
    "the switcher closed after the copy",
    async () => !(await exists("[data-dialog=workspaces]")),
  );
  step(
    "a copy of the workspace (same identifier, another folder) asked before using the stored profiles, and was approved",
  );

  // Removed from the list, the smoke workspace keeps its folder; added
  // again as an existing folder, it opens.
  await openSwitcher();
  await clickOn(`[data-workspace=${json(workspace)}] [data-workspace-remove]`);
  await until(
    "the smoke workspace off the list",
    async () => json(await known()) === json([`${second} (open)`]),
  );
  if (!existsSync(join(workspace, "ws-r1.yaml"))) {
    fail("removing the workspace from the list deleted its files");
  }
  if (
    readFileSync(join(appData, "state.yaml"), "utf8").includes(
      "smoke-workspace",
    )
  ) {
    fail("the removed workspace is still in the app state");
  }
  // Creating over a folder with files in it is refused.
  await fillForm(
    { "workspace-folder": workspace },
    "[data-workspace-form=create]",
  );
  await until("the refusal", async () =>
    (await text("[data-workspace-error]")).includes(
      "not empty; open it as a workspace instead",
    ),
  );
  // The same words as the welcome view: open, not add (#116).
  if (
    (await text("[data-workspace-form=add] label")) !==
      "Open an existing folder" ||
    (await text("[data-workspace-form=add] button[type=submit]")) !== "Open"
  ) {
    fail(`the switcher offers: ${await text("[data-workspace-form=add]")}`);
  }
  await fillForm(
    { "workspace-folder": workspace },
    "[data-workspace-form=add]",
  );
  await until(
    "the smoke workspace added and open",
    async () => (await openName()) === "smoke-workspace",
  );
  await until("the smoke workspace's hosts", () => exists(hostButton));
  const state = readFileSync(join(appData, "state.yaml"), "utf8");
  if (!state.includes("smoke-workspace") || !state.includes("customer-b")) {
    fail(`the app state lists: ${state}`);
  }
  step("a workspace removed from the list kept its folder and was added back");

  // The shortcut opens the switcher too; Escape closes it.
  const ctrlShiftO = {
    key: "O",
    code: "KeyO",
    windowsVirtualKeyCode: 79,
    modifiers: 2 | 8,
  };
  await devtools.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    ...ctrlShiftO,
  });
  await devtools.send("Input.dispatchKeyEvent", {
    type: "keyUp",
    ...ctrlShiftO,
  });
  await until("the switcher from Ctrl+Shift+O", () =>
    exists("[data-dialog=workspaces]"),
  );
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...escape });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...escape });
  await until(
    "the switcher closed",
    async () => !(await exists("[data-dialog=workspaces]")),
  );
  step("Ctrl+Shift+O opens the workspace switcher");
}

/**
 * The palette's actions (#76): typed with the terminal holding the keys,
 * each found by its name and run (by click, or Enter when no host matches),
 * then what it opened is checked and put back.
 */
export async function paletteActions({
  evaluate,
  exists,
  type,
  key,
  ctrlK,
  enter,
  palette,
}) {
  const escape = { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 };
  const action = (id) => `[data-palette-command=${JSON.stringify(id)}]`;
  /** Opens the palette from the terminal, types `query`, and runs the
   * action `id` (by Enter, or by clicking its row). */
  const run = async (id, query, by = "click") => {
    await evaluate(
      `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
    );
    await key(ctrlK);
    await until("the palette", () => exists(`${palette} input`));
    await until("the palette's input focused", () =>
      evaluate(`document.activeElement?.name === "palette-query"`),
    );
    await type(query);
    await until(`the action ${id} for "${query}"`, () => exists(action(id)));
    if (by === "enter") {
      await until(`"${query}" found no host`, async () =>
        evaluate(`(() => {
          const first = document.querySelector("${palette} [role=option]");
          return first?.dataset.paletteCommand === ${JSON.stringify(id)} &&
            first.getAttribute("aria-selected") === "true";
        })()`),
      );
      await key(enter);
    } else {
      await mouseClick(evaluate, action(id));
    }
    await until("the palette closed", async () => !(await exists(palette)));
  };
  const railActive = (view) => exists(`[data-rail=${view}][data-active]`);

  // Every side view, and folding.
  for (const [view, name] of [
    ["snippets", "snippets"],
    ["jobs", "jobs"],
    ["backups", "config backups"],
    ["credentials", "credentials"],
    ["hosts", "hosts"],
  ]) {
    await run(`side-${view}`, name);
    await until(`the ${view} side view from the palette`, () =>
      railActive(view),
    );
    // Every side view and view tab is checked for contrast (#79).
    await checkContrast(evaluate, `side view ${view}`);
  }

  // An address no host has: Quick connect with it filled in; then back to
  // the session.
  const session = `[role=tab][data-tab="${await evaluate(
    `document.querySelector("${SHOWN_SESSION}").closest(".slot").dataset.tab`,
  )}"]`;
  await evaluate(
    `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
  );
  await key(ctrlK);
  await until("the palette's input focused", () =>
    evaluate(`document.activeElement?.name === "palette-query"`),
  );
  await type("203.0.113.77");
  await until("the row for an address", () =>
    exists(`${palette} [data-palette-address][aria-selected=true]`),
  );
  await key(enter);
  await until("Quick connect with the address", () =>
    evaluate(
      `[...document.querySelectorAll("input[name=host]")].some((input) => input.value === "203.0.113.77" && input.checkVisibility())`,
    ),
  );
  await mouseClick(evaluate, session);
  await until("the session shown again", () => exists(SHOWN_SESSION));

  await run("fold-side-view", "fold side view");
  await until("the side view folded from the palette", () =>
    exists("[data-rail-folded]"),
  );
  await run("fold-side-view", "unfold");
  await until(
    "the side view back from the palette",
    async () =>
      !(await exists("[data-rail-folded]")) && (await railActive("hosts")),
  );

  // The view tabs that need no subject, and the three imports.
  for (const [view, query] of [
    ["preferences", "preferences"],
    ["platforms", "platform definitions"],
    ["highlights", "highlight rules"],
    ["python-setup", "python setup"],
    ["csv-import", "import csv"],
    ["nornir-import", "import nornir"],
    ["ssh-config-import", "import ssh config"],
    ["securecrt-import", "import securecrt"],
    ["mobaxterm-import", "import mobaxterm"],
    ["putty-import", "import putty"],
  ]) {
    const tab = `[data-tab-view=${JSON.stringify(view)}]`;
    const before = await exists(tab);
    await run(view, query);
    await until(`the ${view} tab from the palette`, () =>
      evaluate(`(() => {
        const tabs = document.querySelectorAll(${JSON.stringify(tab)});
        return tabs.length === 1 && tabs[0].getAttribute("aria-selected") === "true" &&
          !!document.querySelector(${JSON.stringify(`.slot.view:not([hidden]) [data-view=${view}]`)});
      })()`),
    );
    await checkContrast(evaluate, `view tab ${view}`);
    if (!before) {
      await mouseClick(evaluate, `${tab} [data-tab-close]`);
      await until(`the ${view} tab closed`, async () => !(await exists(tab)));
    }
  }

  // New host and new folder ask in the workspace's dialog; Escape cancels.
  for (const [id, query, title] of [
    ["new-host", "new host", "New host"],
    ["new-folder", "new folder", "New folder"],
  ]) {
    await run(id, query);
    await until(`the ${title} dialog from the palette`, () =>
      evaluate(
        `document.querySelector("[role=dialog] #dialog-title")?.textContent === ${JSON.stringify(title)}`,
      ),
    );
    await checkContrast(evaluate, `dialog ${id}`);
    await key(escape);
    await until(
      `the ${title} dialog cancelled`,
      async () => !(await exists("[role=dialog] #dialog-title")),
    );
  }

  // The switcher, by Enter (no host matches the words).
  await run("switch-workspace", "switch workspace", "enter");
  await until("the switcher from the palette", () =>
    exists("[data-dialog=workspaces]"),
  );
  await checkContrast(evaluate, "workspace switcher");
  await key(escape);
  await until(
    "the switcher closed",
    async () => !(await exists("[data-dialog=workspaces]")),
  );

  // Before anything is typed: the hosts connected to last, and what fits the
  // session in front (#705).
  await evaluate(
    `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
  );
  await key(ctrlK);
  await until("the palette's first list", () =>
    exists(`${palette} ${action("session-duplicate")}`),
  );
  await checkContrast(evaluate, "palette as it opens");
  await key(escape);
  await until("the palette closed", async () => !(await exists(palette)));

  // A theme by its name, and the system's again.
  const shownPalette = () =>
    evaluate("document.documentElement.dataset.palette");
  const themeBefore = await shownPalette();
  await run("theme-ember", "theme ember", "enter");
  await until(
    "Ember from the palette",
    async () => (await shownPalette()) === "ember",
  );
  await run("theme-graphite", "theme graphite");
  await run("theme-system", "theme system");
  await until(
    "the system's theme from the palette",
    async () => (await shownPalette()) === themeBefore,
  );

  // An action of the session in front, which has no key to remember.
  await run("session-hex-view", "hex view");
  await until("the hex view from the palette", () =>
    exists(`${SHOWN_SESSION} [data-hex-view]`),
  );
  await run("session-hex-view", "hex view");
  await until(
    "the hex view closed from the palette",
    async () => !(await exists(`${SHOWN_SESSION} [data-hex-view]`)),
  );
}

/** Ctrl+K finds a host from the terminal, connects to it or shows it in the
 * tree; a saved filter is written to the workspace, applied to the tree
 * and deleted. */
export async function searchAndFilter({
  evaluate,
  text,
  click,
  fillForm,
  type,
  devtools,
  screenshot,
  step,
}) {
  const filters = join(workspace, "_filters.yaml");
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const key = async (spec) => {
    await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...spec });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...spec });
  };
  const ctrlK = {
    key: "k",
    code: "KeyK",
    windowsVirtualKeyCode: 75,
    modifiers: 2,
  };
  const enter = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 };
  const palette = "[role=dialog][aria-label='Search hosts']";
  const hostRow = '[data-host="Lab/smoke-r1.yaml"]';
  const hit = '[data-hit="Lab/smoke-r1.yaml"]';
  const search = async (query) => {
    await key(ctrlK);
    await until("the palette", () => exists(`${palette} input`));
    await until("the palette's input focused", () =>
      evaluate(
        `document.activeElement?.name === "palette-query" || document.activeElement?.outerHTML.slice(0, 80)`,
      ).then((focused) => focused === true || Promise.reject(focused)),
    );
    await type(query);
    await until(`the hit for ${query}`, () =>
      evaluate(`(() => {
        const first = document.querySelector("${palette} [role=option]");
        return first?.dataset.hit === "Lab/smoke-r1.yaml" && first.getAttribute("aria-selected") === "true";
      })()`),
    );
  };
  // A saved filter's chip: a click applies it, another clears it.
  const chip = (name) => `[data-filter-chip=${JSON.stringify(name)}]`;
  const chipPressed = (name) =>
    evaluate(
      `document.querySelector(${JSON.stringify(chip(name))})?.getAttribute("aria-pressed") === "true"`,
    );
  const filterWords = (words) =>
    evaluate(`(() => {
      const input = document.querySelector("input[name=host-filter]");
      input.value = ${JSON.stringify(words)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);

  // Ctrl+K reaches the palette even while the terminal has the keyboard.
  // Shift+Enter shows the host in the tree, opening its folder.
  await mouseClick(evaluate, `nav [data-item=folder][data-path=Lab]`);
  await until("the Lab folder collapsed", async () => !(await exists(hostRow)));
  await evaluate(
    `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
  );
  await search("smoke");
  await screenshot("palette");
  await key({ ...enter, modifiers: 8 });
  await until("the host shown and selected in the tree", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(hostRow)})?.getAttribute("aria-pressed") === "true"`,
    ),
  );
  if (await exists(palette)) fail("the palette stayed open");
  step("Ctrl+K found a host and Shift+Enter showed it in the tree");

  // A field other than the name is searched and shown; Enter connects.
  await search("lab router");
  if (!(await text(hit)).includes("Role: Lab router")) {
    fail(`the hit does not show the matched role: ${await text(hit)}`);
  }
  await key(enter);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("smoke-r1"),
  );
  await click("Cancel");
  step("a search on the role found the host and Enter connected to it");

  await paletteActions({ evaluate, exists, type, key, ctrlK, enter, palette });
  step(
    "the palette opened every side view, the view tabs, new host and folder, both imports and the switcher",
  );

  // The filter field narrows the tree as words are typed.
  const odd = '[data-host="odd.yaml"]';
  await filterWords("lab router");
  await until(
    "the tree narrowed by the filter field",
    async () => (await exists(hostRow)) && !(await exists(odd)),
  );
  await screenshot("filter-field");
  step("the filter field narrowed the tree to the matching hosts");

  // The words are saved as a filter from the chips row (here changed to a
  // role condition), and the tree is viewed through it.
  await clickOn("[data-save-filter]");
  await until("the save filter dialog", () => exists("[role=dialog] form"));
  const offered = await evaluate(`(() => {
    const form = document.querySelector("[role=dialog] form");
    return [form.querySelector("[name=field]").value, form.querySelector("[name=value]").value];
  })()`);
  if (JSON.stringify(offered) !== '["text","lab router"]') {
    fail(`the save filter dialog offers ${JSON.stringify(offered)}`);
  }
  await evaluate(`(() => {
    const select = document.querySelector("[role=dialog] select[name=field]");
    select.value = "role";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm(
    { "filter-name": "Lab routers", value: "lab_router" },
    "[role=dialog] form",
  );
  await until(
    "the filter in the workspace",
    () =>
      existsSync(filters) &&
      readFileSync(filters, "utf8") === "Lab routers:\n  role: lab_router\n",
  );
  await until(
    "the tree viewed through the filter",
    async () =>
      (await exists(hostRow)) &&
      !(await exists(odd)) &&
      (await chipPressed("Lab routers")),
  );
  if (
    await evaluate(`document.querySelector("input[name=host-filter]").value`)
  ) {
    fail("the filter field kept the saved words");
  }
  await screenshot("filter");
  await clickOn(chip("Lab routers"));
  await until(
    "every host back",
    async () => (await exists(odd)) && !(await chipPressed("Lab routers")),
  );
  await clickOn(chip("Lab routers"));
  await until("the filter applied again", async () => !(await exists(odd)));
  step(
    "a filter was saved from the chips row; its chip applies it and clears it",
  );

  // The filter bar runs a snippet and backs up the configs of the hosts it
  // shows (#127: untested until then): each opens its job tab for them.
  for (const [button, title, what] of [
    [
      "[data-filter-run-snippet]",
      "Run a snippet on the hosts of Lab routers",
      "Run snippet",
    ],
    [
      "[data-filter-back-up]",
      "Back up configs of the hosts of Lab routers",
      "Back up configs",
    ],
  ]) {
    await clickOn(button);
    await until(`the job tab of the filter bar's ${what}`, async () =>
      (
        await evaluate(
          `document.querySelector(${JSON.stringify(`${JOB_TAB} h2`)})?.textContent ?? ""`,
        )
      ).includes(title),
    );
    await closeTabOf(evaluate, JOB_TAB);
  }
  step(
    "the filter bar's Run snippet and Back up configs opened a job tab for the filter's hosts",
  );

  await chooseEntry(evaluate, "[data-filter-more]", "delete-filter");
  await until("the delete confirmation", () => exists("[role=dialog] form"));
  await clickOn("[role=dialog] form button[type=submit]");
  await until("the filters file removed", () => !existsSync(filters));
  await until(
    "every host back",
    async () => (await exists(odd)) && !(await exists(chip("Lab routers"))),
  );
  step("the filter was deleted");

  // Conditions beyond "equals" (#148): "not", and an address range, with a
  // bad prefix refused in the dialog with the core's reason.
  const setControl = (name, value) =>
    evaluate(`(() => {
      const control = document.querySelector("[role=dialog] [name=${name}]");
      control.value = ${JSON.stringify(value)};
      control.dispatchEvent(new Event("input", { bubbles: true }));
      control.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const dialogError = () =>
    evaluate(
      `document.querySelector("[role=dialog] [role=alert]")?.textContent ?? ""`,
    );
  const deleteActiveFilter = async () => {
    await chooseEntry(evaluate, "[data-filter-more]", "delete-filter");
    await until("the delete confirmation", () => exists("[role=dialog] form"));
    await clickOn("[role=dialog] form button[type=submit]");
    await until("the filters file removed", () => !existsSync(filters));
    await until(
      "every host back",
      async () => (await exists(odd)) && (await exists(hostRow)),
    );
  };

  // A selected host stays in the tree whatever the filter, so the host that
  // was selected before (the lab router) would not show it leaving: select
  // one the negated filter shows anyway.
  await clickOn(odd);
  await clickOn("[data-save-filter]");
  await until("the save filter dialog", () => exists("[role=dialog] form"));
  await setControl("field", "role");
  await evaluate(`(() => {
    const tick = document.querySelector("[role=dialog] [name=negate]");
    tick.checked = true;
    tick.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm(
    { "filter-name": "Not lab routers", value: "lab_router" },
    "[role=dialog] form",
  );
  await until(
    "the negated filter in the workspace",
    () =>
      existsSync(filters) &&
      readFileSync(filters, "utf8").includes("not: true"),
  );
  await until(
    "the tree viewed through the negated filter: the lab router out, the others in",
    async () => {
      const shown = await evaluate(
        `[...document.querySelectorAll("nav [data-host]")].map((row) => row.dataset.host).join(", ")`,
      );
      const pressed = await chipPressed("Not lab routers");
      if (pressed && (await exists(odd)) && !(await exists(hostRow))) {
        return true;
      }
      throw new Error(
        `chip pressed: ${pressed}; hosts shown: ${shown || "none"}`,
      );
    },
  );
  // The range filter below must show the host it keeps even though the one
  // selected is another: select the lab router, which it keeps.
  const selectLabRouter = async () => {
    await until("the lab router row", () => exists(hostRow));
    await clickOn(hostRow);
  };
  await screenshot("filter-not");
  await deleteActiveFilter();
  step(
    "a negated condition was saved and showed every host but the lab router",
  );

  await selectLabRouter();
  await clickOn("[data-save-filter]");
  await until("the save filter dialog", () => exists("[role=dialog] form"));
  await setControl("field", "address");
  await setControl("match", "cidr");
  await fillForm(
    { "filter-name": "Loopback", value: "127.0.0.0/33" },
    "[role=dialog] form",
  );
  await until("the bad prefix refused with its reason", async () =>
    (await dialogError()).includes("prefix length"),
  );
  if (existsSync(filters)) fail("a bad prefix was saved");
  await setControl("match", "range");
  await fillForm(
    { "filter-name": "Loopback", value: "127.0.0.1-127.0.0.9" },
    "[role=dialog] form",
  );
  await until(
    "the tree viewed through the address range",
    async () =>
      (await exists(hostRow)) &&
      !(await exists(odd)) &&
      (await chipPressed("Loopback")),
  );
  await screenshot("filter-range");
  await deleteActiveFilter();
  step(
    "an address range filter showed the hosts in it; a bad prefix was refused with its reason",
  );
}

/** Files changed outside the app (as by a git pull or an editor) show in
 * the tree and the side panel without a restart, keeping the selection. */
export async function liveReload({ evaluate, text, screenshot, step }) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const odd = 'nav [data-host="odd.yaml"]';
  const pulled = 'nav [data-host="pulled-r1.yaml"]';
  const oddSelected = () =>
    evaluate(
      `document.querySelector(${JSON.stringify(odd)})?.getAttribute("aria-pressed") === "true"`,
    );

  await mouseClick(evaluate, odd);
  await showDetails(evaluate);
  await until("odd.yaml's side panel", async () =>
    (await text(".side h2")).includes("odd"),
  );

  writeFileSync(join(workspace, "pulled-r1.yaml"), "address: 192.0.2.20\n");
  writeFileSync(
    join(workspace, "odd.yaml"),
    "address: 192.0.2.9\nrole: mainframe\nvendor: Juniper\n",
  );
  await until("the new host in the tree", () => exists(pulled));
  await showDetails(evaluate);
  await until("the edited field in the side panel", () =>
    evaluate(
      `document.querySelector(".side [data-summary=vendor]")?.textContent.trim() === "Juniper"`,
    ),
  );
  if (!(await oddSelected())) fail("the reload lost the selection");
  await screenshot("live-reload");
  step("a host added and a host edited on disk showed without a restart");

  rmSync(join(workspace, "pulled-r1.yaml"));
  await until(
    "the deleted host gone from the tree",
    async () => !(await exists(pulled)),
  );
  if (!(await oddSelected())) fail("the reload lost the selection");
  step("a host deleted on disk left the tree; the selection stayed");

  // The workspace folder removed (a network drive that disconnects) and
  // made again with the same files (it reconnects): the Hosts view says
  // it cannot be reached meanwhile, then live reload goes on (#132).
  const unavailable = "[data-workspace-unavailable=unreachable]";
  const kept = join(userData, "smoke-workspace-kept");
  cpSync(workspace, kept, { recursive: true });
  rmSync(workspace, { recursive: true, maxRetries: 10, retryDelay: 200 });
  const said = await until("the workspace said to be unreachable", () =>
    text(unavailable),
  );
  if (!/cannot be reached/.test(said))
    fail(`the unreachable workspace: ${said}`);
  if (!(await exists(odd))) fail("what was shown went with the folder");
  await screenshot("workspace-unreachable");
  cpSync(kept, workspace, { recursive: true });
  rmSync(kept, { recursive: true, maxRetries: 10, retryDelay: 200 });
  await until(
    "the workspace loaded again once back",
    async () => !(await exists(unavailable)),
  );
  writeFileSync(join(workspace, "pulled-r2.yaml"), "address: 192.0.2.21\n");
  const pulledAgain = 'nav [data-host="pulled-r2.yaml"]';
  await until("a host added after the folder came back", () =>
    exists(pulledAgain),
  );
  rmSync(join(workspace, "pulled-r2.yaml"));
  await until("that host gone again", async () => !(await exists(pulledAgain)));
  step(
    "the workspace folder removed and made again: said to be unreachable, then live reload went on",
  );
}

/**
 * Port forwards in the host editor (#126), on a host of its own at the
 * workspace's root: one of the workspace's added (saved to the host's
 * file), one the core refuses (its reason shown, nothing saved), then
 * removed; one of the user's own added at once, kept in the data folder
 * and never in the host's file, shown as asking once the host's file
 * moves it to another address (a pull), kept for the new address only by
 * its "Keep for" button, then removed.
 */
export async function hostEditorForwards({ evaluate, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const hostFile = join(workspace, "fwd-edit.yaml");
  const ownFile = join(appData, "own_forwards.json");
  const read = (file) => (existsSync(file) ? readFileSync(file, "utf8") : "");
  const row = `nav [data-host="fwd-edit.yaml"]`;
  writeFileSync(hostFile, "name: fwd-edit\naddress: 10.9.9.9\n");
  await until("fwd-edit in the tree", () => exists(row));
  await mouseClick(evaluate, row);
  await openHostEditor(evaluate);
  const editor = (selector) => `${HOST_EDITOR} ${selector}`;
  // Types into the add form's fields, as the user does, then adds.
  const add = async (form, fields) => {
    await until(`the ${form} form`, () => exists(editor(form)));
    await evaluate(`(() => {
      for (const [name, value] of ${json(fields)}) {
        const input = document.querySelector(${json(editor(form))} + " [name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    })()`);
    const button = editor(`${form} button[type=submit]`);
    await until("the Add button enabled", () =>
      evaluate(`document.querySelector(${json(button)})?.disabled === false`),
    );
    await mouseClick(evaluate, button);
  };

  // The workspace's: refused as the core says, then added and saved.
  await add("[data-forward-form]", [
    ["new-forward-name", "smoke-web"],
    ["new-forward", "D *:1080"],
  ]);
  await until("the core's refusal", async () =>
    (
      await evaluate(
        `document.querySelector(${json(editor("[data-forward-error]"))})?.textContent ?? ""`,
      )
    ).includes("every address"),
  );
  if ((await unsavedCount(evaluate)) !== 0) {
    fail("a refused forward was taken into the edits");
  }
  await add("[data-forward-form]", [
    ["new-forward-name", "smoke-web"],
    ["new-forward", "L 18080:127.0.0.1:80"],
  ]);
  await until("the forward in the editor", () =>
    exists(editor("[data-forward=smoke-web][data-forward-origin=own]")),
  );
  await saveHostEdits(evaluate);
  await until("the forward in the host's file", () =>
    read(hostFile).includes("smoke-web: L 18080:127.0.0.1:80"),
  );
  await mouseClick(evaluate, editor("[data-forward-remove=smoke-web]"));
  await saveHostEdits(evaluate);
  await until(
    "the forward gone from the host's file",
    () => !read(hostFile).includes("forwards"),
  );
  step(
    "the host editor added a forward to the host's file, showed the core's refusal of another, and removed it",
  );

  // The user's own: kept in the data folder at once, never in the file.
  await add("[data-own-forward-form]", [
    ["new-own-forward-name", "smoke-mine"],
    ["new-own-forward", "D 0"],
  ]);
  await until("your forward in the editor", () =>
    exists(editor("[data-own-forward=smoke-mine]")),
  );
  await until("your forward in the data folder", () =>
    read(ownFile).includes("smoke-mine"),
  );
  if (read(hostFile).includes("smoke-mine")) {
    fail("your own forward was written to the host's file");
  }
  if ((await unsavedCount(evaluate)) !== 0) {
    fail("your own forward counted as an unsaved edit of the host");
  }
  step(
    "the host editor kept a forward of the user's own in the data folder, never in the host's file",
  );

  // The host's file moved to another address outside the app: yours asks
  // there until kept for it, by the button that names the new address.
  writeFileSync(hostFile, "name: fwd-edit\naddress: 10.9.9.8\n");
  const elsewhere = editor(
    "[data-own-forward=smoke-mine] [data-own-forward-elsewhere]",
  );
  await until("your forward shown as asking at the new address", async () =>
    (
      await evaluate(
        `document.querySelector(${json(elsewhere)})?.textContent ?? ""`,
      )
    ).includes("10.9.9.8:22 now"),
  );
  const keepButton = editor("[data-own-forward-keep=smoke-mine]");
  const keepText = await evaluate(
    `document.querySelector(${json(keepButton)})?.textContent ?? ""`,
  );
  if (!keepText.includes("10.9.9.8:22")) {
    fail(`the keep button does not name the new address: ${keepText}`);
  }
  await mouseClick(evaluate, keepButton);
  await until(
    "your forward kept for the new address",
    async () =>
      !(await exists(elsewhere)) && read(ownFile).includes("10.9.9.8"),
  );
  step(
    "a host moved by its file made your forward ask, until kept for the new address it named",
  );

  await mouseClick(evaluate, editor("[data-own-forward-remove=smoke-mine]"));
  await until(
    "your forward removed",
    async () =>
      !(await exists(editor("[data-own-forward=smoke-mine]"))) &&
      !read(ownFile).includes("smoke-mine"),
  );
  step("the host editor removed the forward of the user's own");

  await closeHostEditor(evaluate);
  rmSync(hostFile);
  await until("fwd-edit gone from the tree", async () => !(await exists(row)));
}

/** The inventory is edited from the tree and the side panel, and each
 * change is checked in the workspace files on disk. */
export async function editInventory({
  evaluate,
  text,
  click,
  fillForm,
  changeField,
  changeFolderField,
  centreOf,
  mouse,
  devtools,
  screenshot,
  step,
}) {
  const file = (path) => join(workspace, ...path.split("/"));
  const contents = (path) =>
    existsSync(file(path)) ? readFileSync(file(path), "utf8") : null;
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const dialog = "[role=dialog] form";
  const dialogOpen = () =>
    evaluate(`!!document.querySelector(${JSON.stringify(dialog)})`);
  // The next click must not land on a closing dialog's backdrop (#73): a
  // test that waits for the effect on disk alone can act too soon.
  const dialogClosed = async () => !(await dialogOpen());
  const folderRow = (path) => `nav [data-item=folder][data-path="${path}"]`;
  const hostRow = (id) => `nav [data-host="${id}"]`;
  const hostFile =
    "address: 10.9.0.1\nvendor: Arista\nrack_unit: 12\nrole: firewall\n";
  // What the settings say applies, and where it comes from: in the
  // details sheet (a folder's), or in the host editor tab (`scope`).
  const shows = async (key, expected, scope = ".side") => {
    if (scope === ".side") await showDetails(evaluate);
    return until(
      `${key} shown as "${expected}"`,
      async () =>
        (await text(`${scope} [data-origin="${key}"]`)).trim() === expected,
    );
  };
  // Edits a field of the host editor tab and saves it to the host's file.
  const editorSave = async (selector, value) => {
    await editHostField(evaluate, selector, value);
    await saveHostEdits(evaluate);
  };
  // Clears a setting of the host editor tab (its Clear button) and saves.
  const editorClear = async (label) => {
    await clickOn(`${HOST_EDITOR} [aria-label="${label}"]`);
    await saveHostEdits(evaluate);
  };

  // Every control of the Hosts view's header is fully inside the side
  // view, and no toolbar of text buttons is left.
  const clipped = await evaluate(`(() => {
    const panel = document.querySelector("[data-side-view=hosts]").getBoundingClientRect();
    return [...document.querySelectorAll("[data-side-view=hosts] header button")]
      .filter((b) => {
        const r = b.getBoundingClientRect();
        return r.width === 0 || r.left < panel.left || r.right > panel.right + 0.5;
      })
      .map((b) => b.getAttribute("aria-label") ?? b.textContent.trim());
  })()`);
  if (clipped.length > 0) {
    fail(`Hosts view controls cut off: ${clipped.join(", ")}`);
  }
  if (await evaluate(`!!document.querySelector(".toolbar")`)) {
    fail("a toolbar of text buttons is still there");
  }
  // The add control offers hosts, folders and the imports.
  await clickOn("[data-add-menu]");
  const additions = await evaluate(
    `[...document.querySelectorAll("[data-add-entries] [data-add]")].map((b) => b.dataset.add)`,
  );
  if (JSON.stringify(additions) !== '["host","folder","import","export"]') {
    fail(`the add control offers ${JSON.stringify(additions)}`);
  }
  await screenshot("add-menu");
  await evaluate(
    `window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))`,
  );
  await until(
    "the add menu closed",
    async () =>
      !(await evaluate(`!!document.querySelector("[data-add-entries]")`)),
  );
  step(
    "the Hosts view's controls are visible; one add control offers what to add",
  );

  // A folder and a host, created from the add control at the top level.
  await chooseEntry(evaluate, "[data-workspace-menu]", "settings");
  await chooseEntry(evaluate, "[data-add-menu]", "folder");
  await until("the new folder dialog", dialogOpen);
  await fillForm({ name: "Edge" }, dialog);
  await until("the Edge folder on disk", () => existsSync(file("Edge")));
  await until("the new folder dialog closed", dialogClosed);
  await chooseEntry(evaluate, "[data-add-menu]", "host");
  await until("the new host dialog", dialogOpen);
  await fillForm({ name: "edge-r1", address: "10.9.0.1" }, dialog);
  await until(
    "the new host's file",
    () => contents("Edge/edge-r1.yaml") === "address: 10.9.0.1\n",
  );
  await until("the new host dialog closed", dialogClosed);
  await until("the new host selected in the tree", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(hostRow("Edge/edge-r1.yaml"))})?.getAttribute("aria-pressed") === "true"`,
    ),
  );
  step("a folder and a host were created and written to disk");

  // The sheet summarises the selected host (no fields); the host editor
  // tab edits it, and Save writes its file.
  await showDetails(evaluate);
  await until("the host's side panel", async () =>
    (await text(".side h2")).includes("edge-r1"),
  );
  await openHostEditor(evaluate);
  await editorSave("[name=vendor]", "Arista");
  await until(
    "the vendor in the file",
    () =>
      contents("Edge/edge-r1.yaml") === "address: 10.9.0.1\nvendor: Arista\n",
  );
  await editorSave("[name=rack_unit]", "12");
  await until(
    "the rack unit in the file",
    () =>
      contents("Edge/edge-r1.yaml") ===
      "address: 10.9.0.1\nvendor: Arista\nrack_unit: 12\n",
  );
  // The role is chosen from the list, built-in ones included.
  await editorSave("[name=role]", "firewall");
  await until(
    "the role in the file",
    () => contents("Edge/edge-r1.yaml") === hostFile,
  );
  await until("the role's icon in the tree", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(hostRow("Edge/edge-r1.yaml") + " [data-role-icon]")})?.dataset.roleIcon === "firewall"`,
    ),
  );
  await fillForm(
    { "new-tag": "edge" },
    `${HOST_EDITOR} form:has([name=new-tag])`,
  );
  await saveHostEdits(evaluate);
  await until("the tag in the file", () =>
    contents("Edge/edge-r1.yaml")?.endsWith("tags:\n- edge\n"),
  );
  await fillForm(
    { "new-key": "circuit", "new-value": "CID-77" },
    `${HOST_EDITOR} form:has([name=new-key])`,
  );
  await saveHostEdits(evaluate);
  await until("the custom field in the file", () =>
    contents("Edge/edge-r1.yaml")?.endsWith("custom:\n  circuit: CID-77\n"),
  );
  await editorSave('[data-custom="circuit"]', "CID-78");
  await until("the edited custom field in the file", () =>
    contents("Edge/edge-r1.yaml")?.endsWith("custom:\n  circuit: CID-78\n"),
  );
  await screenshot("host-details");
  await editorClear("Remove tag edge");
  await until(
    "the tag removed from the file",
    async () => !contents("Edge/edge-r1.yaml")?.includes("tags:"),
  );
  await editorClear("Remove field circuit");
  await until(
    "the custom field removed from the file",
    () => contents("Edge/edge-r1.yaml") === hostFile,
  );
  step(
    "the host editor saved fields, a role, tags and custom fields to the file on Save",
  );

  // One click copies a field's value.
  await devtools.send("Browser.grantPermissions", {
    permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"],
  });
  await clickOn(`${HOST_EDITOR} [aria-label="Copy management address"]`);
  await until("the copied address on the clipboard", async () => {
    const { result } = await devtools.send("Runtime.evaluate", {
      expression: "navigator.clipboard.readText()",
      awaitPromise: true,
      returnByValue: true,
    });
    return result.value === "10.9.0.1";
  });
  step("a field value was copied with one click");

  // Renaming from the side panel renames the file.
  await editorSave("[name=name]", "edge-r2");
  await until(
    "the renamed host file",
    () =>
      contents("Edge/edge-r2.yaml") === hostFile &&
      !existsSync(file("Edge/edge-r1.yaml")),
  );
  step("renaming a host renamed its file");
  await closeHostEditor(evaluate);

  // Dragging the host onto another folder moves its file (in the whole
  // tree: the details sheet closed, back to the tree).
  if (await evaluate(`!!document.querySelector("[data-details-close]")`)) {
    await clickOn("[data-details-close]");
  }
  await until(
    "the details sheet closed",
    async () =>
      !(await evaluate(`!!document.querySelector("[data-details-sheet]")`)),
  );
  const from = await centreOf(hostRow("Edge/edge-r2.yaml"));
  const to = await centreOf(folderRow("Lab"));
  await mouse("mousePressed", from, { button: "left", clickCount: 1 });
  for (let i = 1; i <= 5; i++) {
    const at = {
      x: from.x + ((to.x - from.x) * i) / 5,
      y: from.y + ((to.y - from.y) * i) / 5,
    };
    await mouse("mouseMoved", at, { button: "left", buttons: 1 });
  }
  await mouse("mouseReleased", to, { button: "left", clickCount: 1 });
  await until(
    "the dragged host's file in Lab",
    () =>
      contents("Lab/edge-r2.yaml") === hostFile &&
      !existsSync(file("Edge/edge-r2.yaml")),
  );
  step("dragging a host onto a folder moved its file");

  // The side panel shows each effective setting and where it comes from,
  // and sets and clears it on the host.
  await until("the moved host in the tree", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(hostRow("Lab/edge-r2.yaml"))})`,
    ),
  );
  await clickOn(hostRow("Lab/edge-r2.yaml"));
  await openHostEditor(evaluate);
  const inEditor = HOST_EDITOR;
  await shows("port", `${SSH_PORT} · from Lab`, inEditor);
  await shows("protocol", "ssh · default", inEditor);
  await shows("serial.baud_rate", "9600 · default", inEditor);
  await shows("connect_timeout", "15 · default", inEditor);
  await editorSave("[name=setting-connect_timeout]", "40");
  await until(
    "the connect timeout in the host's file",
    () =>
      contents("Lab/edge-r2.yaml") ===
      "address: 10.9.0.1\nconnect_timeout: 40\nvendor: Arista\nrack_unit: 12\nrole: firewall\n",
  );
  await shows("connect_timeout", "40 · set on this host", inEditor);
  await editorClear("Clear Connect timeout (seconds)");
  await until(
    "the connect timeout cleared from the host's file",
    () => contents("Lab/edge-r2.yaml") === hostFile,
  );
  // Keepalive and anti-idle (#111): rows in the same panel, written to the
  // host's file, the anti-idle string with its warning always in view.
  await shows("keepalive", "one per connect timeout", inEditor);
  await shows("keepalive_max", "2 · default", inEditor);
  await shows("anti_idle", "off · default", inEditor);
  await editorSave("[name=setting-keepalive]", "off");
  await editorSave("[name=setting-keepalive_max]", "4");
  await editorSave("[name=setting-anti_idle]", "3600");
  await editorSave("[name=setting-anti_idle_send]", "x");
  await until("the keepalive and anti-idle settings in the host's file", () => {
    const written = contents("Lab/edge-r2.yaml");
    return (
      written.includes("keepalive: off\n") &&
      written.includes("keepalive_max: 4\n") &&
      written.includes("anti_idle: 3600\n") &&
      written.includes("anti_idle_send: x\n")
    );
  });
  await shows("keepalive", "off · set on this host", inEditor);
  if (
    await evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [data-setting-note="anti_idle_send"]`)})?.hidden !== false`,
    )
  ) {
    fail("the anti-idle string does not warn that it is typed into the device");
  }
  step(
    "the host editor sets the keepalive, how many may go unanswered and anti-idle, and warns that the string is typed into the device",
  );
  await editorClear("Clear Keepalive (seconds, or off)");
  await editorClear("Clear Keepalives that may go unanswered");
  await editorClear("Clear Anti-idle (seconds, or off)");
  await editorClear("Clear Anti-idle string");
  await until(
    "the keepalive and anti-idle settings cleared from the host's file",
    () => contents("Lab/edge-r2.yaml") === hostFile,
  );
  await editorSave("[name=setting-legacy_crypto]", "on");
  await until(
    "the host's own setting in its file",
    () =>
      contents("Lab/edge-r2.yaml") ===
      "address: 10.9.0.1\nlegacy_crypto: true\nvendor: Arista\nrack_unit: 12\nrole: firewall\n",
  );
  await shows("legacy_crypto", "on · set on this host", inEditor);
  await screenshot("host-settings");
  await editorClear("Clear Legacy crypto");
  await until(
    "the host's setting cleared from its file",
    () => contents("Lab/edge-r2.yaml") === hostFile,
  );
  await shows("legacy_crypto", "off · default", inEditor);
  // The platform is a setting too: its own value goes after the vendor.
  await shows("platform", "none", inEditor);
  await editorSave("[name=setting-platform]", "srlinux");
  await until(
    "the host's platform in its file",
    () =>
      contents("Lab/edge-r2.yaml") ===
      "address: 10.9.0.1\nvendor: Arista\nplatform: srlinux\nrack_unit: 12\nrole: firewall\n",
  );
  await shows("platform", "srlinux · set on this host", inEditor);
  await editorClear("Clear Platform");
  await until(
    "the host's platform cleared from its file",
    () => contents("Lab/edge-r2.yaml") === hostFile,
  );
  await shows("platform", "none", inEditor);
  await closeHostEditor(evaluate);
  step(
    "the host editor showed effective settings and origins, set and cleared one",
  );

  // The host editor saves only on Save (#10): edits wait as unsaved changes
  // (counted in the editor and in the tab's name) until Save writes the
  // host's file; Revert drops them; leaving them (another host, closing
  // the tab) asks first. Tried on the Room field of Lab/edge-r2.
  const edge = "Lab/edge-r2.yaml";
  const roomOf = () => contents(edge)?.match(/^room: (.*)$/m)?.[1] ?? null;
  const unsavedIs = (count) =>
    until(
      `${count} unsaved changes`,
      async () => (await unsavedCount(evaluate)) === count,
    );
  const tabTitle = () =>
    evaluate(`document.querySelector("[data-tab-view=host]")?.title ?? ""`);
  const answerUnsaved = async (choice) => {
    await until("the unsaved-changes question", () =>
      exists("[data-confirm-unsaved]"),
    );
    await clickOn(`[data-confirm-unsaved] [data-unsaved=${choice}]`);
    await until(
      "the unsaved-changes question answered",
      async () => !(await exists("[data-confirm-unsaved]")),
    );
  };
  const otherHost = await evaluate(
    `document.querySelector('nav [data-host]:not([data-host="${edge}"])')?.dataset.host ?? null`,
  );
  if (otherHost === null) fail("no other host in the tree to switch to");
  const selectEdge = async () => {
    await clickOn(hostRow(edge));
    await until("the host editor on edge-r2", () =>
      evaluate(
        `document.querySelector("[data-view=host]")?.dataset.hostEditor === ${json(edge)}`,
      ),
    );
  };
  await clickOn(hostRow(edge));
  await openHostEditor(evaluate);

  // Edit, see the count, Save, see the file.
  await editHostField(evaluate, "[name=room]", "R7");
  await unsavedIs(1);
  if (!(await tabTitle()).includes("(1)")) {
    fail(`the tab does not count the unsaved change: ${await tabTitle()}`);
  }
  if (
    !(await text(`${HOST_EDITOR} [data-unsaved-count]`)).includes(
      "1 unsaved change",
    )
  ) {
    fail("the editor does not say how many changes are unsaved");
  }
  await sleep(300);
  if (contents(edge) !== hostFile) fail("an edit was written before Save");
  await saveHostEdits(evaluate);
  await until("the room in the file after Save", () => roomOf() === "R7");
  await screenshot("host-editor-saved");

  // Edit again, Revert: the file and the field are as saved.
  await editHostField(evaluate, "[name=room]", "R8");
  await unsavedIs(1);
  await clickOn(`${HOST_EDITOR} [data-host-revert]`);
  await unsavedIs(0);
  await until("the field back to what is saved", () =>
    evaluate(
      `document.querySelector("${HOST_EDITOR} [name=room]")?.value === "R7"`,
    ),
  );
  await sleep(300);
  if (roomOf() !== "R7") fail(`Revert changed the file: room ${roomOf()}`);
  step(
    "an edit showed as an unsaved change, Save wrote the file, Revert dropped the next edit",
  );

  // Edit, switch host: the question; Cancel stays, Save writes, Discard drops.
  await editHostField(evaluate, "[name=room]", "R9");
  await unsavedIs(1);
  await clickOn(hostRow(otherHost));
  await answerUnsaved("cancel");
  await until("the tree selecting edge-r2 again", () =>
    evaluate(
      `document.querySelector(${json(hostRow(edge))})?.getAttribute("aria-pressed") === "true"`,
    ),
  );
  await unsavedIs(1);
  if (roomOf() !== "R7") fail("Cancel wrote or dropped the edit");
  await clickOn(hostRow(otherHost));
  await answerUnsaved("save");
  await until("the room saved by the question", () => roomOf() === "R9");
  await until("the editor on the other host", () =>
    evaluate(
      `document.querySelector("[data-view=host]")?.dataset.hostEditor === ${json(otherHost)}`,
    ),
  );
  await selectEdge();
  await editHostField(evaluate, "[name=room]", "R10");
  await unsavedIs(1);
  await clickOn(hostRow(otherHost));
  await answerUnsaved("discard");
  await until("the editor on the other host again", () =>
    evaluate(
      `document.querySelector("[data-view=host]")?.dataset.hostEditor === ${json(otherHost)}`,
    ),
  );
  await sleep(300);
  if (roomOf() !== "R9") fail(`Discard changed the file: room ${roomOf()}`);
  step(
    "switching host with unsaved edits asked; Cancel stayed, Save wrote them, Discard dropped them",
  );

  // Edit, close the tab: the question; Cancel keeps the tab, Discard drops,
  // Save writes.
  await selectEdge();
  await editHostField(evaluate, "[name=room]", "R11");
  await unsavedIs(1);
  await clickOn("[data-tab-view=host] [data-tab-close]");
  await answerUnsaved("cancel");
  if (!(await exists("[data-view=host]"))) fail("Cancel closed the tab");
  await unsavedIs(1);
  await clickOn("[data-tab-view=host] [data-tab-close]");
  await answerUnsaved("discard");
  await until(
    "the host editor tab closed by Discard",
    async () => !(await exists("[data-view=host]")),
  );
  if (roomOf() !== "R9")
    fail(`closing with Discard changed the file: room ${roomOf()}`);
  await openHostEditor(evaluate);
  await editHostField(evaluate, "[name=room]", "R12");
  await unsavedIs(1);
  await clickOn("[data-tab-view=host] [data-tab-close]");
  await answerUnsaved("save");
  await until(
    "the host editor tab closed by Save",
    async () => !(await exists("[data-view=host]")),
  );
  await until("the room saved on closing", () => roomOf() === "R12");
  step(
    "closing the tab with unsaved edits asked; Cancel kept the tab, Discard dropped them, Save wrote them",
  );

  // Back as it was.
  await clickOn(hostRow(edge));
  await openHostEditor(evaluate);
  await editHostField(evaluate, "[name=room]", "");
  await saveHostEdits(evaluate);
  await until("the room removed from the file", () => roomOf() === null);
  await closeHostEditor(evaluate);

  // A folder's description is saved to its settings file.
  await clickOn(folderRow("Edge"));
  await showDetails(evaluate);
  await until(
    "the folder's side panel",
    async () => (await text(".side h2")) === "Edge",
  );
  await changeFolderField("[name=folder-description]", "Edge routers");
  await until(
    "the folder settings file",
    () => contents("Edge/_folder.yaml") === "description: Edge routers\n",
  );
  step("a folder description was written to its settings file");

  // A git pull changes it while another is typed (#596): the details show
  // both, and write nothing until told which to keep.
  const bothDescriptions = ".side [data-changed-on-disk]";
  for (const [typed, pulled, keep] of [
    ["Core routers", "Pulled routers", "mine"],
    ["Other routers", "Edge routers", "theirs"],
  ]) {
    const kept = keep === "mine" ? typed : pulled;
    await evaluate(`(() => {
      const box = document.querySelector(".side [name=folder-description]");
      box.value = ${json(typed)};
      box.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    writeFileSync(file("Edge/_folder.yaml"), `description: ${pulled}\n`);
    await until("both descriptions shown", async () =>
      ((await text(bothDescriptions)) ?? "").includes(pulled),
    );
    await clickOn(`${bothDescriptions} [data-changed-keep=${keep}]`);
    await until(
      `the description after "${keep}"`,
      async () =>
        !(await exists(bothDescriptions)) &&
        contents("Edge/_folder.yaml") === `description: ${kept}\n` &&
        (await evaluate(
          `document.querySelector(".side [name=folder-description]").value`,
        )) === kept,
    );
  }
  step("a folder description changed on disk while typed was a choice");

  // A setting on a folder is written to its settings file.
  await changeFolderField("[name=setting-environment]", "lab");
  await until(
    "the folder's setting in its file",
    () =>
      contents("Edge/_folder.yaml") ===
      "description: Edge routers\nenvironment: lab\n",
  );
  await shows("environment", "lab · set on this folder");
  await changeFolderField("[name=setting-platform]", "eos");
  await until(
    "the folder's platform in its file",
    () =>
      contents("Edge/_folder.yaml") ===
      "description: Edge routers\nplatform: eos\nenvironment: lab\n",
  );
  await shows("platform", "eos · set on this folder");
  await clickOn('.side [aria-label="Clear Platform"]');
  await until(
    "the folder's platform cleared from its file",
    () =>
      contents("Edge/_folder.yaml") ===
      "description: Edge routers\nenvironment: lab\n",
  );
  await shows("platform", "none");
  step("a setting on a folder was written to its settings file");

  // Platform definitions, in their tab (opened from the details sheet's
  // platform setting, then from the palette): the folder's platform finds
  // none yet; one is created, a built-in changed and reset, a bad pattern
  // refused, and an external edit of the file picked up.
  const platformsFile = "_platforms.yaml";
  const platformsDialog = "[data-view=platforms]";
  const platformMatch = () =>
    evaluate(
      `document.querySelector(".side [data-platform-match]")?.getAttribute("data-platform-match") ?? null`,
    );
  const platformRow = (name) => `${platformsDialog} [data-platform="${name}"]`;
  const platformSource = (name) =>
    evaluate(
      `document.querySelector(${JSON.stringify(platformRow(name))})?.getAttribute("data-platform-source") ?? null`,
    );
  const platformsShown = () =>
    evaluate(`(() => {
      const view = document.querySelector("${platformsDialog}");
      return !!view && !view.closest("[hidden]") &&
        !!document.querySelector("[data-tab-view=platforms]");
    })()`);
  const openPlatforms = async (from) => {
    if (from === "sheet") {
      await chooseEntry(evaluate, "[data-workspace-menu]", "platforms");
    } else {
      // Ctrl+K, then the palette's command.
      await evaluate(
        `window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", code: "KeyK", ctrlKey: true, bubbles: true }))`,
      );
      await until("the palette", () =>
        evaluate(`!!document.querySelector("input[name=palette-query]")`),
      );
      await evaluate(`(() => {
        const input = document.querySelector("input[name=palette-query]");
        input.value = "platform definitions";
        input.dispatchEvent(new Event("input", { bubbles: true }));
      })()`);
      await until("the platforms command in the palette", () =>
        evaluate(
          `!!document.querySelector("[data-palette-command=platforms]")`,
        ),
      );
      await clickOn("[data-palette-command=platforms]");
    }
    await until(`the platforms tab (from the ${from})`, platformsShown);
  };
  const closePlatforms = async () => {
    await closeTabOf(evaluate, platformsDialog);
    await until(
      "the platforms tab closed",
      async () =>
        !(await evaluate(
          `!!document.querySelector("${platformsDialog}") || !!document.querySelector("[data-tab-view=platforms]")`,
        )),
    );
  };
  const platformForm = `${platformsDialog} [data-platform-form]`;
  const formOpen = () =>
    evaluate(`!!document.querySelector(${JSON.stringify(platformForm)})`);

  await changeFolderField("[name=setting-platform]", "RouterOS");
  await until(
    "the folder's platform finds no definition",
    async () => (await platformMatch()) === "",
  );
  await openPlatforms("sheet");
  if (
    !(await evaluate(`!!document.querySelector(".side [data-platform-match]")`))
  )
    fail("the details sheet is not in view beside the platforms tab");
  for (const name of ["srlinux", "eos", "frr", "ios", "nxos", "junos"]) {
    if ((await platformSource(name)) !== "builtIn") {
      fail(`the built-in platform ${name} is not listed as built in`);
    }
  }
  await clickOn(`${platformsDialog} [data-platform-action=new]`);
  await until("the new platform form", formOpen);
  if (
    !(await evaluate(
      `!!document.querySelector(${JSON.stringify(`${platformForm} [data-platform-note=file-folder]`)})?.textContent.includes("Where files belong")`,
    ))
  )
    fail("the platform form does not say what the file folder is for");
  await fillForm(
    {
      "platform-name": "mikrotik",
      "platform-other-names": "routeros, mikro",
      "platform-prompt": "\\[\\S+@\\S+\\] >",
      "platform-show-config": "/export",
      "platform-file-folder": "flash/",
    },
    platformForm,
  );
  await until(
    "the new definition in the platforms file",
    () =>
      contents(platformsFile) ===
      "mikrotik:\n  other_names:\n  - routeros\n  - mikro\n  prompt: \\[\\S+@\\S+\\] >\n  show_config: /export\n  file_folder: flash/\n",
  );
  await until(
    "the new definition listed",
    async () => (await platformSource("mikrotik")) === "workspace",
  );
  // A save says whether it approved the definition on this computer
  // (#212): a new one is.
  const platformSaved = () =>
    evaluate(
      `document.querySelector("${platformsDialog} [data-platform-saved]")?.getAttribute("data-platform-saved") ?? null`,
    );
  await until(
    "the new definition approved with its save",
    async () => (await platformSaved()) === "approved",
  );
  if (
    (await evaluate(
      `document.querySelector(${JSON.stringify(`${platformRow("mikrotik")} [data-platform-file-folder]`)})?.textContent ?? null`,
    )) !== "files in flash/"
  )
    fail("the new definition's file folder is not listed");
  await screenshot("platforms");

  // A built-in changed: only the difference is written; reset removes it.
  await clickOn(`${platformRow("eos")} [data-platform-action=edit]`);
  await until("the eos form", formOpen);
  const timing = await evaluate(
    `["platform-pager-pattern", "platform-quiet-timeout", "platform-command-timeout"].map((name) => !!document.querySelector(${JSON.stringify(platformForm)} + " [name=" + name + "]"))`,
  );
  if (JSON.stringify(timing) !== JSON.stringify([true, true, true])) {
    fail(`the platform form lacks pager and timeout fields: ${timing}`);
  }
  step(
    "the platform form shows the pager pattern, the quiet time and the longest command (#157)",
  );
  await fillForm(
    {
      "platform-disable-paging": "terminal pager 0",
      "platform-file-folder": "/mnt/flash/images",
    },
    platformForm,
  );
  await until("the changed built-in in the platforms file", () =>
    contents(platformsFile)?.endsWith(
      "eos:\n  disable_paging: terminal pager 0\n  file_folder: /mnt/flash/images\n",
    ),
  );
  await until(
    "eos listed as changed",
    async () => (await platformSource("eos")) === "changed",
  );
  await clickOn(`${platformRow("eos")} [data-platform-action=reset]`);
  await until(
    "the reset built-in gone from the platforms file",
    () => !contents(platformsFile)?.includes("eos:"),
  );
  await until(
    "eos listed as built in again",
    async () => (await platformSource("eos")) === "builtIn",
  );

  // Guarded commands (#120): a built-in definition starts with none of
  // its own (the app's are not in it); what the form adds is written as
  // the difference, and reset takes it away again.
  await clickOn(`${platformRow("eos")} [data-platform-action=edit]`);
  await until("the eos form", formOpen);
  const guardedField = await evaluate(
    `document.querySelector(${JSON.stringify(`${platformForm} [name=platform-guarded-commands]`)})?.value ?? null`,
  );
  if (guardedField !== "")
    fail(`eos's guarded commands field shows ${JSON.stringify(guardedField)}`);
  await fillForm({ "platform-guarded-commands": "kill all" }, platformForm);
  await until("the added guarded command in the platforms file", () =>
    contents(platformsFile)?.endsWith("eos:\n  guarded_commands: kill all\n"),
  );
  await clickOn(`${platformRow("eos")} [data-platform-action=reset]`);
  await until(
    "the guarded command gone with the reset",
    () => !contents(platformsFile)?.includes("eos:"),
  );
  step("a platform definition added a guarded command, and reset removed it");

  // Secret patterns (#346): what the form adds to the masking is written
  // as the difference, and reset takes it away again.
  await clickOn(`${platformRow("eos")} [data-platform-action=edit]`);
  await until("the eos form", formOpen);
  await fillForm(
    { "platform-secret-patterns": "auth-token (\\S+)" },
    platformForm,
  );
  await until("the secret pattern in the platforms file", () =>
    /eos:\n {2}secret_patterns: .*auth-token \(\\S\+\)/.test(
      contents(platformsFile) ?? "",
    ),
  );
  await clickOn(`${platformRow("eos")} [data-platform-action=reset]`);
  await until(
    "the secret pattern gone with the reset",
    () => !contents(platformsFile)?.includes("eos:"),
  );
  step("a platform definition added a secret pattern, and reset removed it");

  // What a whole configuration looks like (#512): built in for eos, and
  // changed in the form as the rest.
  await clickOn(`${platformRow("eos")} [data-platform-action=edit]`);
  await until("the eos form", formOpen);
  const endField = await evaluate(
    `document.querySelector(${JSON.stringify(`${platformForm} [name=platform-config-end]`)})?.value ?? null`,
  );
  if (endField !== "^end$")
    fail(`eos's end of a configuration shows ${JSON.stringify(endField)}`);
  await fillForm({ "platform-config-min-lines": "6" }, platformForm);
  await until("the least number of lines in the platforms file", () =>
    /eos:\n {2}config_min_lines: ['"]?6['"]?\n/.test(
      contents(platformsFile) ?? "",
    ),
  );
  await clickOn(`${platformRow("eos")} [data-platform-action=reset]`);
  await until(
    "the least number of lines gone with the reset",
    () => !contents(platformsFile)?.includes("eos:"),
  );
  step("a platform definition says what a whole configuration looks like");

  // A pattern that cannot be used is refused, and the file stays.
  const before = contents(platformsFile);
  await clickOn(`${platformsDialog} [data-platform-action=new]`);
  await until("the new platform form", formOpen);
  await fillForm(
    { "platform-name": "bad", "platform-prompt": "(" },
    platformForm,
  );
  await until("the refused pattern's message", () =>
    evaluate(
      `!!document.querySelector("${platformsDialog} [data-platform-error-message]")`,
    ),
  );
  if (contents(platformsFile) !== before) {
    fail("a refused definition changed the platforms file");
  }
  await clickOn(`${platformsDialog} [data-platform-action=cancel]`);
  await closePlatforms();
  step(
    "platform definitions in a tab opened from the details sheet were created, changed, reset and refused",
  );

  // The folder's platform (another name of the new definition) finds it,
  // and the platform field offers the defined platforms.
  await until(
    "the folder's platform finds the new definition",
    async () => (await platformMatch()) === "mikrotik",
  );
  const offered = await evaluate(
    `[...document.querySelectorAll("#platforms option")].map((o) => o.value)`,
  );
  for (const name of ["srlinux", "eos", "junos", "mikrotik"]) {
    if (!offered.includes(name)) {
      fail(`the platform field does not offer ${name}: ${offered.join(", ")}`);
    }
  }

  // Written by someone else (#212): an edit to it here saves, approves
  // nothing and says so.
  writeFileSync(
    file(platformsFile),
    "mikrotik:\n  prompt: 'theirs>'\n  other_names: routeros\n",
  );
  await openPlatforms("palette");
  await until("the definition someone else wrote", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(platformRow("mikrotik"))})?.textContent.includes("theirs>") ?? false`,
    ),
  );
  await clickOn(`${platformRow("mikrotik")} [data-platform-action=edit]`);
  await until("the mikrotik form", formOpen);
  await fillForm({ "platform-show-config": "/export terse" }, platformForm);
  await until(
    "the edit saved and not approved",
    async () => (await platformSaved()) === "notApproved",
  );
  if (!contents(platformsFile)?.includes("show_config: /export terse"))
    fail("the edit to someone else's definition was not saved");
  await screenshot("platform-saved-not-approved");
  await closePlatforms();
  step(
    "a definition saved in the platform editor is approved on this computer when it is new, and not when someone else wrote what it replaces",
  );

  // Edited outside the app: a broken prompt is shown and not used.
  writeFileSync(
    file(platformsFile),
    "mikrotik:\n  prompt: '(oops'\n  other_names: routeros\n",
  );
  await until(
    "the external edit picked up",
    async () => (await platformMatch()) === "",
  );
  await openPlatforms("palette");
  await until("the broken pattern shown with its definition", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${platformRow("mikrotik")} [data-platform-error]`)})`,
    ),
  );
  await clickOn(`${platformRow("mikrotik")} [data-platform-action=delete]`);
  await until(
    "the platforms file gone with its last definition",
    () => contents(platformsFile) === null,
  );
  // A definition typed and not saved (#666): closing the tab asks first.
  await clickOn(`${platformsDialog} [data-platform-action=new]`);
  await until("the new platform form", formOpen);
  await closeUnsavedForm(
    evaluate,
    "platforms",
    "the form for a new platform",
    "platform-name",
    "not-saved",
  );
  if (contents(platformsFile) !== null)
    fail("closing the tab saved the platform that was not saved");
  step(
    "closing the platforms with a definition not saved asked first: Cancel kept what was typed, Close tab dropped it",
  );
  await clickOn('.side [aria-label="Clear Platform"]');
  await until(
    "the folder's platform cleared again",
    () =>
      contents("Edge/_folder.yaml") ===
      "description: Edge routers\nenvironment: lab\n",
  );
  step(
    "a folder's platform found its definition, and an external edit was picked up in the platforms tab opened from the palette",
  );

  // Moving a folder from its context menu.
  const openMenu = async (selector) => {
    await mouseClick(evaluate, selector, { button: "right" });
    await until("the context menu", () =>
      evaluate(`!!document.querySelector("[role=menu]")`),
    );
  };
  await openMenu(folderRow("Edge"));
  await clickEntry(evaluate, "move");
  await until("the move dialog", dialogOpen);
  await fillForm({ folder: "Lab" }, dialog);
  await until("the moved folder", () =>
    existsSync(file("Lab/Edge/_folder.yaml")),
  );
  await until("the move dialog closed", dialogClosed);
  step("a folder was moved from its context menu");

  // An empty folder is deleted at once; one with files in it asks first.
  await until("the moved folder in the tree", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(folderRow("Lab/Edge"))})`,
    ),
  );
  await openMenu(folderRow("Lab/Edge"));
  await clickEntry(evaluate, "delete");
  await until("the empty folder deleted", () => !existsSync(file("Lab/Edge")));
  await openMenu(folderRow("Lab"));
  await clickEntry(evaluate, "delete");
  await until("the delete confirmation", async () =>
    /Lab holds \d+ files, 2 of them hosts\./.test(await text("[role=dialog]")),
  );
  await screenshot("delete-confirmation");
  if (!existsSync(file("Lab/smoke-r1.yaml"))) {
    fail("the folder was deleted before the confirmation");
  }
  const deleteFiles = () =>
    evaluate(
      `document.querySelector("[role=dialog] button[type=submit]").textContent.trim()`,
    );
  if (!/^Delete \d+ files$/.test(await deleteFiles()))
    fail(`the delete button says "${await deleteFiles()}"`);
  await clickOn("[role=dialog] button[type=submit]");
  await until("the folder with hosts deleted", () => !existsSync(file("Lab")));
  // The files go before the dialog does: the next part clicks the tabs.
  await until(
    "the delete confirmation closed",
    async () => !(await evaluate(`!!document.querySelector("[role=dialog]")`)),
  );
  step("deleting a folder with hosts asked for confirmation first");

  // One that shows no host, since its only one has a merge conflict in it,
  // asks too (#516).
  mkdirSync(file("Conflict"));
  writeFileSync(
    file("Conflict/r1.yaml"),
    "<<<<<<< HEAD\naddress: 192.0.2.1\n=======\naddress: 192.0.2.2\n>>>>>>> theirs\n",
  );
  await until("the folder with a merge conflict in the tree", () =>
    exists(folderRow("Conflict")),
  );
  await openMenu(folderRow("Conflict"));
  await clickEntry(evaluate, "delete");
  await until("the question about the unread host", async () =>
    (await text("[role=dialog]")).includes(
      "Conflict holds 1 file, a host that could not be read.",
    ),
  );
  await screenshot("delete-unread-hosts");
  if (!existsSync(file("Conflict/r1.yaml")))
    fail("the unread host was deleted before the confirmation");
  if ((await deleteFiles()) !== "Delete 1 file")
    fail(`the delete button says "${await deleteFiles()}"`);
  await clickOn("[role=dialog] button[type=submit]");
  await until("the folder deleted", () => !existsSync(file("Conflict")));
  await until("the question closed", dialogClosed);
  step("deleting a folder whose host could not be read asked first");
}
