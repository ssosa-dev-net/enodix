// Areas of the end-to-end smoke test (scripts/smoke.mjs). Tabs and split panes, multi-send, layouts kept over a close, the side views.

import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  PASSWORD,
  SHOWN_SESSION,
  SIDE_PANEL_WIDTH,
  SIDE_VIEW_KEPT,
  SSH_PORT,
  USERNAME,
  appData,
  checkHeaderLine,
  closeHostEditor,
  expandFolder,
  fail,
  foldedToolEntries,
  mouseAt,
  mouseClick,
  narrowFrame,
  paneTool,
  pressIn,
  pressKey,
  reachable,
  readClipboard,
  screenOf,
  sendWaitingLogins,
  sessionAction,
  showSideView,
  until,
  windowCommand,
  workspace,
  writeClipboard,
} from "./helpers.mjs";

// The rail and the side view: each icon shows its view and says so,
// clicking the open one folds the side view and any icon brings it back;
// each view has its shortcut. Dragging the side view's edge resizes it
// (saved when the drag ends), double-clicking resets it and the terminal
// keeps its room. There is no right column: details open as a sheet over
// the Hosts view (from the row, the context menu or a key), follow the
// selection and close back to the tree.
export async function sidePanels({
  evaluate,
  mouse,
  centreOf,
  devtools,
  screenshot,
  step,
}) {
  const width = (selector) =>
    evaluate(
      `Math.round(document.querySelector(${JSON.stringify(selector)})?.getBoundingClientRect().width ?? -1)`,
    );
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const left = "[data-side-view]";
  const drag = async (selector, dx) => {
    const from = await centreOf(selector);
    // Off the hide button in the middle of the handle.
    const start = { x: from.x, y: from.y - 80 };
    await mouse("mouseMoved", start);
    await mouse("mousePressed", start, { button: "left", clickCount: 1 });
    for (let step = 1; step <= 5; step++) {
      await mouse(
        "mouseMoved",
        { x: start.x + (dx * step) / 5, y: start.y },
        { button: "left", buttons: 1 },
      );
    }
    await mouse(
      "mouseReleased",
      { x: start.x + dx, y: start.y },
      { button: "left", clickCount: 1 },
    );
  };
  const shortcut = async (letter) => {
    const press = {
      key: letter,
      code: `Key${letter}`,
      windowsVirtualKeyCode: letter.charCodeAt(0),
      modifiers: 2 | 8,
    };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...press,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...press });
  };
  const railClick = (view) => mouseClick(evaluate, `[data-rail=${view}]`);
  const openView = () =>
    evaluate(
      `document.querySelector("[data-rail][data-active]")?.dataset.rail ?? null`,
    );

  // Room for wider panels: the window is widened for this part (the
  // terminal keeps 320 px, so at 800 px neither panel could grow).
  const { windowId, bounds } = await devtools.send(
    "Browser.getWindowForTarget",
  );
  await devtools.send("Browser.setWindowBounds", {
    windowId,
    bounds: { width: 1400, height: bounds.height },
  });
  await until(
    "the wider window",
    async () => (await evaluate("window.innerWidth")) >= 1300,
  );

  // Every icon has a name and a tooltip; Hosts is open.
  const icons = await evaluate(`[...document.querySelectorAll(
    "[data-rail], [data-open-preferences]")].map((b) => ({
      name: b.getAttribute("aria-label"), title: b.title }))`);
  if (
    icons.length !== 6 ||
    icons.some((icon) => !icon.name || !icon.title.includes(icon.name))
  ) {
    fail(`the rail's icons: ${JSON.stringify(icons)}`);
  }
  await showSideView(evaluate, "hosts");
  if ((await openView()) !== "hosts") fail("the rail does not show Hosts");
  // The toolbar of text buttons is gone.
  if (await exists(".toolbar")) fail("the toolbar is still there");
  step(`the rail has ${icons.length} named icons with tooltips`);

  // Each icon shows its view; the open one folds it; any icon brings it back.
  for (const view of ["snippets", "jobs", "backups", "credentials", "hosts"]) {
    await railClick(view);
    await until(
      `the ${view} view from the rail`,
      async () =>
        (await exists(`[data-side-view=${view}]`)) &&
        (await openView()) === view,
    );
  }
  await railClick("hosts");
  await until(
    "the side view folded",
    async () => !(await exists(left)) && (await openView()) === null,
  );
  await screenshot("side-view-folded");
  await railClick("jobs");
  await until("the jobs view after folding", () =>
    exists("[data-side-view=jobs]"),
  );
  step("the rail switches the side view, folds it, and opens it again");

  // By keyboard: each view's letter, and Ctrl+Shift+B folds.
  for (const [letter, view] of [
    ["H", "hosts"],
    ["S", "snippets"],
    ["J", "jobs"],
    ["G", "backups"],
    ["L", "credentials"],
  ]) {
    await shortcut(letter);
    await until(`the ${view} view by Ctrl+Shift+${letter}`, () =>
      exists(`[data-side-view=${view}]`),
    );
  }
  await shortcut("B");
  await until(
    "the side view folded by Ctrl+Shift+B",
    async () => !(await exists(left)),
  );
  await shortcut("B");
  await until("the side view back by Ctrl+Shift+B", () =>
    exists("[data-side-view=credentials]"),
  );
  await shortcut("H");
  await until("the hosts view by Ctrl+Shift+H", () =>
    exists("[data-side-view=hosts]"),
  );
  step("each side view and folding have a shortcut");

  // A host is selected: no details until asked, and no right column.
  const sheet = "[data-side-view=hosts] [data-details-sheet]";
  const sheetName = () =>
    evaluate(`document.querySelector("${sheet} h2")?.textContent ?? null`);
  await mouseClick(evaluate, `nav [data-host]`);
  await sleep(300);
  if (await exists(sheet)) fail("selecting a host opened its details");
  if (
    await exists(
      "[data-panel-resizer=right], [data-reveal-panel], .layout > aside.side",
    )
  ) {
    fail("the right column is still there");
  }
  const columnsRoom = await evaluate(`(() => {
    const rail = document.querySelector(".layout > :first-child").getBoundingClientRect().width;
    const side = document.querySelector("[data-side-view]").getBoundingClientRect().width;
    const centre = document.querySelector(".layout > .centre").getBoundingClientRect();
    return Math.abs(rail + side + centre.width - window.innerWidth) <= 2;
  })()`);
  if (!columnsRoom)
    fail("the terminal area does not take the rest of the window");
  step(
    "with a host selected there is no right column; the terminals take the space",
  );

  // From the row's details control: a sheet over the side view, never over
  // a terminal.
  const firstHost = await evaluate(
    `document.querySelector("nav [data-host]").dataset.label`,
  );
  await mouseClick(evaluate, `nav li:has(> [data-host]) > [data-row-details]`);
  await until(
    "the details sheet from the row",
    async () => (await sheetName()) === firstHost,
  );
  const sheetPlace = await evaluate(`(() => {
    const sheet = document.querySelector("${sheet}").getBoundingClientRect();
    const side = document.querySelector("[data-side-view]").getBoundingClientRect();
    const centre = document.querySelector(".layout > .centre").getBoundingClientRect();
    // A summary (#10): the facts, no fields.
    const summary = [...document.querySelectorAll("${sheet} [data-summary]")].map((s) => s.dataset.summary);
    const fields = document.querySelectorAll("${sheet} input, ${sheet} select, ${sheet} textarea").length;
    return { inside: sheet.left >= side.left - 0.5 && sheet.right <= side.right + 0.5,
      clear: sheet.right <= centre.left + 0.5, tree: !!document.querySelector("[data-side-view=hosts] nav"),
      ways: !!document.querySelector("${sheet} [data-ways-in] [data-connect=default]"),
      summary, fields };
  })()`);
  if (
    !sheetPlace.inside ||
    !sheetPlace.clear ||
    !sheetPlace.tree ||
    !sheetPlace.ways
  ) {
    fail(`the details sheet's place: ${JSON.stringify(sheetPlace)}`);
  }
  if (
    sheetPlace.summary.join(",") !==
      "vendor,model,site,platform,credential_profile" ||
    sheetPlace.fields !== 0
  ) {
    fail(`the sheet's summary: ${JSON.stringify(sheetPlace)}`);
  }
  await screenshot("details-sheet");
  step(
    "a row's details control opened the sheet over the side view, with the tree above it",
  );

  const json = (value) => JSON.stringify(value);
  const text = async (selector) =>
    evaluate(`document.querySelector(${json(selector)})?.textContent ?? ""`);
  // The sheet fits its width without scrolling sideways, and its height
  // without scrolling when it has the room (~400 px); the three menus sit
  // on one row; the summary has no fields.
  const fit = await evaluate(`(() => {
    const sheet = document.querySelector("${sheet}");
    const body = sheet.querySelector(".body");
    const tops = ["open", "run", "more"].map((name) =>
      Math.round(sheet.querySelector("[data-menu-" + name + "]")?.getBoundingClientRect().top ?? -1));
    return { width: Math.round(sheet.getBoundingClientRect().width),
      height: Math.round(sheet.getBoundingClientRect().height),
      scrollX: body.scrollWidth > body.clientWidth + 1,
      scrollY: body.scrollHeight > body.clientHeight + 1,
      content: body.scrollHeight, tops };
  })()`);
  if (fit.scrollX) fail(`the sheet scrolls sideways: ${JSON.stringify(fit)}`);
  if (fit.tops.some((top) => top < 0 || top !== fit.tops[0])) {
    fail(
      `the Open, Run and More menus are not on one row: ${JSON.stringify(fit)}`,
    );
  }
  if (fit.height >= 400 && fit.scrollY) {
    fail(
      `the sheet scrolls although it is ${fit.height} px tall: ${JSON.stringify(fit)}`,
    );
  }
  step(`the host's sheet is a summary that fits (${JSON.stringify(fit)})`);

  // The menus: Enter, Space and the arrows open them, the arrows, Home and
  // End move, Escape closes and returns to the button, Tab closes.
  const trigger = (name) => `${sheet} [data-menu-${name}]`;
  const menuOf = (name) => `${trigger(name)} + [role=menu]`;
  const focused = () =>
    evaluate(`(() => {
      const item = document.activeElement;
      return item?.getAttribute("role") === "menuitem"
        ? [...item.closest("[role=menu]").querySelectorAll("[role=menuitem]")].indexOf(item)
        : item?.hasAttribute("data-menu-open") ? "open button"
        : item?.hasAttribute("data-menu-run") ? "run button"
        : item?.tagName ?? null;
    })()`);
  const expanded = (name) =>
    evaluate(
      `document.querySelector(${json(trigger(name))}).getAttribute("aria-expanded")`,
    );
  const focusButton = (name) =>
    evaluate(`document.querySelector(${json(trigger(name))}).focus()`);
  for (const name of ["open", "run", "more"]) {
    const attributes = await evaluate(`(() => {
      const button = document.querySelector(${json(trigger(name))});
      return [button.getAttribute("aria-haspopup"), button.getAttribute("aria-expanded")];
    })()`);
    if (json(attributes) !== json(["menu", "false"])) {
      fail(`the ${name} button's ARIA: ${json(attributes)}`);
    }
  }
  await focusButton("open");
  await pressKey(evaluate, "Enter");
  await until("the Open menu opened by Enter", () => exists(menuOf("open")));
  if ((await expanded("open")) !== "true") fail("Open is not aria-expanded");
  if ((await focused()) !== 0)
    fail(`Enter focused ${await focused()}, not the first entry`);
  await pressKey(evaluate, "ArrowDown");
  if ((await focused()) !== 1) fail(`ArrowDown focused ${await focused()}`);
  await pressKey(evaluate, "End");
  const lastOpen = await evaluate(
    `document.querySelectorAll(${json(menuOf("open") + " [role=menuitem]")}).length - 1`,
  );
  if ((await focused()) !== lastOpen) fail(`End focused ${await focused()}`);
  await pressKey(evaluate, "ArrowDown");
  if ((await focused()) !== 0)
    fail("ArrowDown past the last entry did not wrap");
  await pressKey(evaluate, "ArrowUp");
  if ((await focused()) !== lastOpen)
    fail("ArrowUp from the first did not wrap");
  await pressKey(evaluate, "Home");
  if ((await focused()) !== 0) fail("Home did not focus the first entry");
  await screenshot("details-open-menu");
  await pressKey(evaluate, "Escape");
  await until(
    "the Open menu closed by Escape",
    async () => !(await exists(menuOf("open"))),
  );
  if ((await focused()) !== "open button")
    fail("Escape did not return to the button");
  if (!(await exists(sheet))) fail("Escape in the menu closed the sheet");
  if ((await expanded("open")) !== "false") fail("Open stays aria-expanded");
  // Space on the Run button, ArrowUp on it opens at the last entry.
  await focusButton("run");
  await pressKey(evaluate, " ");
  await until("the Run menu opened by Space", () => exists(menuOf("run")));
  const runItems = await evaluate(
    `[...document.querySelectorAll(${json(menuOf("run") + " [role=menuitem]")})].map((b) => [...b.attributes].find((a) => a.name.startsWith("data-"))?.name)`,
  );
  if (
    json(runItems) !==
    json([
      "data-host-run-snippet",
      "data-host-run-script",
      "data-host-send-file",
      "data-host-fetch-file",
      "data-host-back-up",
      "data-host-enrich",
      "data-host-neighbours",
    ])
  ) {
    fail(`the Run menu holds ${json(runItems)}`);
  }
  await pressKey(evaluate, "Tab");
  await until(
    "the Run menu closed by Tab",
    async () => !(await exists(menuOf("run"))),
  );
  await focusButton("more");
  await pressKey(evaluate, "ArrowUp");
  await until("the More menu opened by ArrowUp", () => exists(menuOf("more")));
  const more = await evaluate(`(() => {
    const menu = document.querySelector(${json(menuOf("more"))});
    const kids = [...menu.children].map((el) => el.getAttribute("role") === "separator" ? "---" : el.textContent.trim());
    const del = menu.querySelector("[data-host-delete]");
    return { kids, focusedLast: document.activeElement === del, danger: del && getComputedStyle(del).color };
  })()`);
  if (
    json(more.kids) !== json(["Move…", "---", "Delete…"]) ||
    !more.focusedLast
  ) {
    fail(`the More menu: ${json(more)}`);
  }
  // A press outside closes it, and nothing is run.
  await mouseClick(evaluate, `${sheet} h2`);
  await until(
    "the More menu closed by a press outside",
    async () => !(await exists(menuOf("more"))),
  );
  if (await exists("[role=dialog]"))
    fail("a press outside the menu ran an action");
  step(
    "Open, Run and More menus open with Enter, Space and arrows, move with arrows, Home and End, and close with Escape, Tab or a press outside",
  );

  // Edit host: the sheet's button shows its shortcut; it and the shortcut
  // open the host editor tab on this host.
  const editLabel = await text(`${sheet} [data-details-edit]`);
  if (!editLabel.includes("Edit host") || !editLabel.includes("Ctrl+Shift+E")) {
    fail(`the Edit host button reads "${editLabel.trim()}"`);
  }
  await mouseClick(evaluate, `${sheet} [data-details-edit]`);
  await until("the host editor from Edit host", () =>
    exists("[data-view=host]"),
  );
  await closeHostEditor(evaluate);
  await pressKey(evaluate, "E", "KeyE", 2 | 8);
  await until("the host editor from Ctrl+Shift+E", () =>
    exists("[data-view=host]"),
  );
  await closeHostEditor(evaluate);
  step("Edit host, and Ctrl+Shift+E, opened the host editor tab");

  // It follows the selection in the tree, folders too (the workspace's
  // settings control selects the top folder).
  const firstId = await evaluate(
    `document.querySelector("nav [data-host]").dataset.host`,
  );
  const rootName = await evaluate(
    `document.querySelector("[data-open-workspaces]").textContent.trim()`,
  );
  await mouseClick(evaluate, `[data-workspace-settings]`);
  await until(
    "the sheet following the selection to a folder",
    async () =>
      (await exists("[data-details-sheet=folder]")) &&
      (await sheetName()) === rootName,
  );
  await mouseClick(evaluate, `nav [data-host="${firstId}"]`);
  await until(
    "the sheet back on the host",
    async () => (await sheetName()) === firstHost,
  );
  step("the open sheet follows the selection in the tree");

  // Back to the tree.
  await mouseClick(evaluate, `${sheet} [data-details-close]`);
  await until("the sheet closed by Back", async () => !(await exists(sheet)));
  // By key.
  await shortcut("D");
  await until("the sheet opened by Ctrl+Shift+D", () => exists(sheet));
  await shortcut("D");
  await until(
    "the sheet closed by Ctrl+Shift+D",
    async () => !(await exists(sheet)),
  );
  // From the context menu, which holds every action of the details.
  await mouseClick(evaluate, "nav [data-host]", { button: "right" });
  await until("the host's context menu", () =>
    exists("[role=menu] [data-menu]"),
  );
  const menuEntries = await until("the menu's ways in", () =>
    evaluate(`(() => {
      const ids = [...document.querySelectorAll("[role=menu] [data-menu]")].map((b) => b.dataset.menu);
      return ids.filter((id) => id.startsWith("connect-")).length === 2 && ids;
    })()`),
  );
  for (const entry of [
    "connect",
    "details",
    "run-snippet",
    "run-script",
    "back-up",
    "enrich",
    "config-history",
    "log-folder",
    "move",
    "delete",
  ]) {
    if (!menuEntries.includes(entry)) {
      fail(`the context menu has no ${entry}: ${menuEntries.join(", ")}`);
    }
  }
  await screenshot("host-context-menu");
  await mouseClick(evaluate, `[role=menu] [data-menu=details]`);
  await until("the sheet opened from the context menu", () => exists(sheet));
  // Another side view takes its place; Hosts comes back without it.
  await railClick("snippets");
  await until("the snippets view", () => exists("[data-side-view=snippets]"));
  await railClick("hosts");
  await until("the hosts view", () => exists("[data-side-view=hosts]"));
  if (await exists(sheet)) fail("the sheet outlived its side view");
  step(
    `details open from the context menu (${menuEntries.length} entries) and by Ctrl+Shift+D, and close back to the tree`,
  );

  const before = await width(left);
  await drag("[data-panel-resizer=left]", 150);
  await until(
    "the wider side view",
    async () => Math.abs((await width(left)) - (before + 150)) <= 2,
  );
  step(
    `dragging the side view's edge widened it (${before} to ${before + 150} px)`,
  );

  // As far as it goes: the terminal keeps at least 320 px.
  await drag("[data-panel-resizer=left]", 3000);
  await until(
    "the terminal area keeps its room",
    async () => (await width(".layout > .centre")) >= 318,
  );
  step("the side view cannot squeeze the terminal below 320 px");

  // On the handle, off the hide button in its middle (as for the drags).
  const handle = await centreOf("[data-panel-resizer=left]");
  const onHandle = { x: handle.x, y: handle.y - 80 };
  if (
    !(await evaluate(
      `document.elementFromPoint(${onHandle.x}, ${onHandle.y}) === document.querySelector("[data-panel-resizer=left]")`,
    ))
  )
    fail("the side view's edge cannot be reached off its hide button");
  await mouseAt(evaluate, onHandle, { double: true });
  await until(
    "the default width after a double-click",
    async () => (await width(left)) === 288,
  );
  step("double-clicking the edge restored the default width");

  // The edge's own button folds the side view too.
  await mouseClick(evaluate, `[data-hide-panel=left]`);
  await until(
    "the side view folded by its edge",
    async () => !(await exists(left)),
  );
  await railClick("hosts");
  await until("the side view back", () => exists(left));

  // A width for the restart to find, set by dragging.
  await drag(
    "[data-panel-resizer=left]",
    SIDE_PANEL_WIDTH - (await width(left)),
  );
  await until(
    `the side view at ${SIDE_PANEL_WIDTH} px`,
    async () => (await width(left)) === SIDE_PANEL_WIDTH,
  );
  await showSideView(evaluate, SIDE_VIEW_KEPT);
  // The width is saved through the core after the drag ends.
  await until(`the width ${SIDE_PANEL_WIDTH} saved`, () =>
    new RegExp(`^left_panel_width: *${SIDE_PANEL_WIDTH}$`, "m").test(
      readFileSync(join(appData, "preferences.yaml"), "utf8"),
    ),
  );
  await screenshot("panels-resized");
  await devtools.send("Browser.setWindowBounds", { windowId, bounds });
}

/**
 * A layout kept for later (#104), after `filesTab` (its `files-login`
 * profile stays): two sessions, one to a production host, saved from the
 * palette under a name; closed; the layout opened again from the palette.
 * Every tab comes back closed and nothing connects by itself; "Connect all"
 * connects the host that is not production, and the production host only
 * by its own tab's button, which names it.
 */
export async function keptLayouts({
  evaluate,
  fillForm,
  doubleClick,
  screen,
  type,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const devtools = evaluate.devtools;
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
  const palette = "[role=dialog][aria-label='Search hosts']";
  const folder = join(workspace, "Kept");
  const layoutsFile = join(appData, "layouts.json");
  const name = "Smoke routers";
  const tabs = () =>
    evaluate(`[...document.querySelectorAll("[role=tab][data-tab]")].map((tab) => ({
      id: Number(tab.dataset.tab),
      state: tab.dataset.tabState ?? null,
    }))`);
  const row = (host) => `nav [data-host="${host}"]`;
  const runPalette = async (id, query) => {
    await evaluate(`document.activeElement?.blur()`);
    await key(ctrlK);
    await until("the palette", () => exists(`${palette} input`));
    await until("the palette's input focused", () =>
      evaluate(`document.activeElement?.name === "palette-query"`),
    );
    await type(query);
    const action = `[data-palette-command=${json(id)}]`;
    await until(`the action ${id}`, () => exists(action));
    await mouseClick(evaluate, action);
    await until("the palette closed", async () => !(await exists(palette)));
  };

  // Closes the tab `id`, answering the question a live session asks.
  const closeTab = async (id) => {
    await clickOn(`[role=tab][data-tab="${id}"] [data-tab-close]`);
    await until(
      "the tab closed or its question",
      async () =>
        (await exists("[data-confirm-close]")) ||
        (await tabs()).every((tab) => tab.id !== id),
    );
    if (await exists("[data-confirm-close]")) {
      await clickOn("[data-confirm=close]");
    }
    await until("the tab closed", async () =>
      (await tabs()).every((tab) => tab.id !== id),
    );
  };

  // Start from no tabs.
  for (let open = await tabs(); open.length > 0; open = await tabs()) {
    await closeTab(open[0].id);
  }

  mkdirSync(folder, { recursive: true });
  writeFileSync(
    join(folder, "_folder.yaml"),
    `credential_profile: files-login\nport: ${SSH_PORT}\n`,
  );
  writeFileSync(join(folder, "kept-r1.yaml"), "address: 127.0.0.1\n");
  writeFileSync(
    join(folder, "kept-prod.yaml"),
    "address: 127.0.0.1\nenvironment: production\n",
  );
  try {
    const folderRow = 'nav button[data-item=folder][data-path="Kept"]';
    await until("the Kept folder in the tree", () => exists(folderRow));
    await expandFolder(evaluate, folderRow);
    await until(
      "the kept hosts in the tree",
      async () =>
        (await exists(row("Kept/kept-r1.yaml"))) &&
        (await exists(row("Kept/kept-prod.yaml"))),
    );
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the kept hosts");
    await doubleClick(row("Kept/kept-r1.yaml"));
    await until("kept-r1 connected", async () =>
      (await tabs()).some((tab) => tab.state === "connected"),
    );
    await doubleClick(row("Kept/kept-prod.yaml"));
    await until(
      "both hosts connected",
      async () =>
        (await tabs()).filter((tab) => tab.state === "connected").length === 2,
    );
    await until("the production prompt", async () =>
      (await screen()).includes("test-ssh$"),
    );

    // Saved from the palette, under a name.
    await runPalette("layout-save", "layout");
    await until("the name asked", () => exists("[data-save-layout]"));
    // Closing the window (as Alt+F4 does: the Close button is behind) asks
    // over it (#628). Escape answers that alone, and the name has the
    // keyboard again.
    await windowCommand(evaluate, "close");
    await until("the quit question over the name", () =>
      exists("[data-confirm-quit]"),
    );
    await reachable(evaluate, "[data-quit=cancel]");
    await pressKey(evaluate, "Escape");
    await until(
      "the quit question gone",
      async () => !(await exists("[data-confirm-quit]")),
    );
    await until("the name with the keyboard again", () =>
      evaluate(
        `document.activeElement?.matches("[data-save-layout] [name=layout-name]")`,
      ),
    );
    // Filling the form submits it.
    await fillForm({ "layout-name": name }, "[data-save-layout] form");
    await until(
      "the name dialog closed",
      async () => !(await exists("[data-save-layout]")),
    );
    await until(
      "the layout written",
      () =>
        existsSync(layoutsFile) &&
        readFileSync(layoutsFile, "utf8").includes(name),
    );
    const written = readFileSync(layoutsFile, "utf8");
    if (written.includes(PASSWORD) || written.includes("password")) {
      fail("the kept layouts file holds a password");
    }
    step("a layout was saved from the palette under a name");

    // Opening it needs the sessions closed: they end with their tabs.
    for (let open = await tabs(); open.length > 0; open = await tabs()) {
      await closeTab(open[0].id);
    }
    // A snippet editor with unsaved text is asked about first (#538).
    await runPalette("new-snippet", "New snippet");
    const editor = ".slot.view:not([hidden]) [data-view=snippet]";
    await until("the snippet editor", () => exists(`${editor} textarea`));
    await evaluate(`(() => {
      const area = document.querySelector(${json(`${editor} textarea`)});
      area.value = "not saved";
      area.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await until("the unsaved mark", () => exists(`${editor}[data-unsaved]`));
    // And so is the form of a highlight rule with something typed (#678).
    await runPalette("highlights", "Highlight rules");
    const rules = ".slot.view:not([hidden]) [data-view=highlights]";
    await until("the highlight rules", () =>
      exists(`${rules} [data-rule=new]`),
    );
    await clickOn(`${rules} [data-rule=new]`);
    await until("the rule form", () => exists("[data-rule-form]"));
    await evaluate(`(() => {
      const field = document.querySelector("[data-rule-form] [name=rule-name]");
      field.value = "not saved";
      field.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    for (const answer of ["cancel", "discard"]) {
      await runPalette(`layout-open-${name}`, "Open layout");
      await until("the unsaved-changes question", () =>
        exists("[data-confirm-unsaved]"),
      );
      await clickOn(`[data-confirm-unsaved] [data-unsaved=${answer}]`);
      await until(
        "the question answered",
        async () => !(await exists("[data-confirm-unsaved]")),
      );
      if (
        answer === "cancel" &&
        !(await exists("[data-view=snippet][data-unsaved]"))
      )
        fail("Cancel dropped the snippet editor");
    }
    await until("the question about the rule form", () =>
      exists("[data-confirm-layout] [data-layout-forms='1']"),
    );
    await clickOn("[data-confirm-layout] [data-layout-confirm=open]");
    step(
      "opening a layout asked about an unsaved snippet first, then about a highlight rule form",
    );
    await until("the tabs came back", async () => {
      // The two view tabs, which it replaces, have no state.
      const open = await tabs();
      return open.length === 2 && open.every((tab) => tab.state);
    });
    const restored = await tabs();
    if (restored.some((tab) => tab.state !== "disconnected")) {
      fail(`a restored tab is not closed: ${json(restored)}`);
    }
    // The shown tab is the production host's: its closed bar names it.
    await until("the production host's closed bar", () =>
      evaluate(`(() => {
        const button = document.querySelector("${SHOWN_SESSION} [data-closed-connect]");
        return !!button && button.textContent.includes("(production)");
      })()`),
    );
    await until("the closed tabs said", () => exists("[data-closed-tabs]"));
    // Nothing connected by itself: give a connection time to show.
    await new Promise((resolve) => setTimeout(resolve, 1500));
    if ((await tabs()).some((tab) => tab.state !== "disconnected")) {
      fail("a restored tab connected by itself");
    }
    await screenshot("restored-layout");
    step(
      "the layout opened again with every tab closed, the production host's button naming it, and nothing connected by itself",
    );

    // One action connects all but the production host.
    await clickOn("[data-connect-all]");
    await until(
      "the other host connected",
      async () =>
        (await tabs()).filter((tab) => tab.state === "connected").length === 1,
    );
    await new Promise((resolve) => setTimeout(resolve, 1500));
    const afterAll = await tabs();
    if (
      afterAll.filter((tab) => tab.state === "connected").length !== 1 ||
      !(await exists("[data-closed-connect]")) ||
      (await exists("[data-connect-all]"))
    ) {
      fail(`Connect all left the tabs as ${json(afterAll)}`);
    }
    step(
      "Connect all connected the host that is not production, and the production host stayed closed",
    );

    // The production host connects from its own tab.
    await clickOn("[data-closed-connect]");
    await until("the production host connected", async () =>
      (await tabs()).every((tab) => tab.state === "connected"),
    );
    step("the production host connected from its own tab's button");

    // Deleted from the palette.
    await runPalette(`layout-delete-${name}`, "Delete layout");
    await until(
      "the layout forgotten",
      () => !readFileSync(layoutsFile, "utf8").includes(name),
    );
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Sessions in tabs, split panes, WebGL on visible terminals only, hidden
 * terminals brought up to date, and twenty sessions at once. */
export async function tabsAndPanes({
  evaluate,
  fillForm,
  centreOf,
  mouse,
  devtools,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const press = async (key, code, windowsVirtualKeyCode, modifiers) => {
    const event = { key, code, windowsVirtualKeyCode, modifiers };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  const CTRL = 2;
  const SHIFT = 8;
  const nextTab = () => press("Tab", "Tab", 9, CTRL);
  const previousTab = () => press("Tab", "Tab", 9, CTRL | SHIFT);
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
  // Every tab, pane by pane: [{ pane, tabs: [{ id, name, state, selected }] }].
  const layout = () =>
    evaluate(`[...document.querySelectorAll(".pane")].map((pane) => ({
      pane: Number(pane.dataset.pane),
      active: pane.classList.contains("active"),
      tabs: [...pane.querySelectorAll("[role=tab]")].map((tab) => ({
        id: Number(tab.dataset.tab),
        name: tab.querySelector("[data-tab-name]").textContent,
        state: tab.dataset.tabState,
        selected: tab.getAttribute("aria-selected") === "true",
      })),
    }))`);
  const allTabs = async () => (await layout()).flatMap((pane) => pane.tabs);
  const activeTab = async () =>
    (await layout()).find((pane) => pane.active)?.tabs.find((t) => t.selected)
      ?.id ?? null;
  const slot = (tab) => `.slot[data-tab="${tab}"]`;
  const screenOfTab = (tab) => screenOf(evaluate, slot(tab));
  // Whether each terminal draws with WebGL: [{ tab, hidden, webgl, lost }].
  const renderers = () =>
    evaluate(`[...document.querySelectorAll(".slot[data-tab]")].map((slot) => {
      const canvas = slot.querySelector(".xterm-screen canvas:not(.xterm-link-layer)");
      const gl = canvas?.getContext("webgl2");
      return {
        tab: Number(slot.dataset.tab),
        hidden: slot.hidden,
        webgl: !!gl,
        lost: gl ? gl.isContextLost() : null,
      };
    })`);
  const checkRenderers = async (where) => {
    const all = await renderers();
    const wrong = all.filter(
      (r) => r.hidden === r.webgl || (r.webgl && r.lost),
    );
    if (wrong.length > 0) {
      fail(`${where}: WebGL not only on visible terminals: ${json(all)}`);
    }
  };
  const confirmClose = async (choice) => {
    await until("the close confirmation", () => exists("[data-confirm-close]"));
    await clickOn(`[data-confirm=${choice}]`);
    await until(
      "the confirmation gone",
      async () => !(await exists("[data-confirm-close]")),
    );
  };
  // Opens a quick-connect session in a new tab of the active pane and
  // waits for its prompt; returns its tab.
  const openSession = async () => {
    const before = new Set((await allTabs()).map((tab) => tab.id));
    await paneTool(
      evaluate,
      `document.querySelector(".pane.active [data-tab-bar]")`,
      "new-tab",
      "the active pane",
    );
    await until("the quick-connect form", () => exists("input[name=host]"));
    await fillForm({
      host: "127.0.0.1",
      port: String(SSH_PORT),
      username: USERNAME,
      password: PASSWORD,
    });
    const tab = await until(
      "the new tab",
      async () => (await allTabs()).find((t) => !before.has(t.id))?.id,
    );
    if ((await activeTab()) !== tab) fail("the new tab is not shown");
    await until(`tab ${tab} connected`, async () =>
      (await allTabs()).some((t) => t.id === tab && t.state === "connected"),
    );
    await until(`tab ${tab}'s prompt`, async () =>
      (await screenOfTab(tab)).includes("test-ssh$"),
    );
    return tab;
  };
  const drag = async (fromSelector, toSelector, offsetX = 0) => {
    const from = await centreOf(fromSelector);
    const to = await centreOf(toSelector);
    to.x += offsetX;
    // Over the tab first, then in steps to the target, as a hand would: a
    // press with no move before it, then one jump, was missed now and then.
    await mouse("mouseMoved", from);
    await mouse("mousePressed", from, { button: "left", clickCount: 1 });
    await mouse(
      "mouseMoved",
      { x: from.x + 10, y: from.y + 2 },
      {
        button: "left",
        buttons: 1,
      },
    );
    for (let step = 1; step <= 4; step++) {
      await mouse(
        "mouseMoved",
        {
          x: from.x + 10 + ((to.x - from.x - 10) * step) / 4,
          y: from.y + 2 + ((to.y - from.y - 2) * step) / 4,
        },
        { button: "left", buttons: 1 },
      );
    }
    await mouse("mouseReleased", to, { button: "left", clickCount: 1 });
  };

  // Start from no tabs: closed sessions close at once, live ones ask.
  for (let left = await allTabs(); left.length > 0; left = await allTabs()) {
    const [tab] = left;
    await clickOn(`[data-tab="${tab.id}"] [data-tab-close]`);
    if (tab.state !== "disconnected") await confirmClose("close");
    await until("the tab closed", async () =>
      (await allTabs()).every((t) => t.id !== tab.id),
    );
  }
  if (await exists("[data-session-switch]")) {
    fail("the session switcher is still there");
  }

  // Each session opens in a new tab named after its host, showing its state.
  const a = await openSession();
  const b = await openSession();
  let tabs = await allTabs();
  if (
    tabs.length !== 2 ||
    tabs.some((t) => t.name !== "127.0.0.1" || t.state !== "connected")
  ) {
    fail(`unexpected tabs: ${json(tabs)}`);
  }
  await screenshot("tabs");
  step("each session opened in its own tab, named after the host, connected");

  // Next, previous and moving tabs from the keyboard.
  await nextTab();
  await until(
    "the next tab (round to the first)",
    async () => (await activeTab()) === a,
  );
  await previousTab();
  await until("the previous tab", async () => (await activeTab()) === b);
  await press("PageUp", "PageUp", 33, CTRL);
  await until(
    "the previous tab (Ctrl+PageUp)",
    async () => (await activeTab()) === a,
  );
  await press("PageDown", "PageDown", 34, CTRL | SHIFT);
  await until(
    "the tab moved right",
    async () => json((await allTabs()).map((t) => t.id)) === json([b, a]),
  );
  // Dragging the tab back before the other one.
  await drag(`[data-tab="${a}"]`, `[data-tab="${b}"]`, -20);
  await until(
    "the tab dragged back",
    async () => json((await allTabs()).map((t) => t.id)) === json([a, b]),
  );
  step(
    "Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+PageUp switch tabs; tabs reorder by keyboard and drag",
  );

  // A hidden terminal parses its output out of sight, without drawing it
  // (#102), and shows it when shown.
  await clickOn(`[data-tab="${a}"]`);
  await until("tab A shown", async () => (await activeTab()) === a);
  await type("later 2 hidden-update\r");
  await until("the command echoed", async () =>
    (await screenOfTab(a)).includes("later 2 hidden-update"),
  );
  await nextTab();
  await until("tab B shown", async () => (await activeTab()) === b);
  // A tab not shown that printed something is marked (#106).
  await until("tab A marked for its output", () =>
    exists(`[data-tab="${a}"][data-tab-unseen=output]`),
  );
  // It arrives after the new prompt: `test-ssh$ hidden-update`.
  const arrived = async () => /\$ hidden-update/.test(await screenOfTab(a));
  await until("the output parsed while hidden", arrived);
  if (
    (await activeTab()) !== b ||
    !(await evaluate(`document.querySelector('${slot(a)}').hidden`))
  ) {
    fail("tab A was shown before its output was checked");
  }
  await checkRenderers("one tab hidden");
  await previousTab();
  await until("the output there once shown", arrived);
  step(
    "a hidden terminal parsed its output out of sight and showed it when shown",
  );
  await until(
    "the mark gone once tab A was shown",
    async () => !(await exists(`[data-tab="${a}"][data-tab-unseen]`)),
  );
  step("a tab not shown was marked for its new output until it was shown");

  // A session in a tab not shown keeps being read, and logged, for as long
  // as it runs (#102): over 3 MiB sent to tab A while tab B is shown (the
  // old limit stopped the device after about 1.25 MiB) is in A's log while
  // A is still hidden, and its end is on A's screen once shown.
  const FLOOD_LINES = 280000;
  const FLOOD_BYTES = 3 << 20;
  await type(`later-lines 5 ${FLOOD_LINES}\r`);
  await until("the flood command echoed", async () =>
    (await screenOfTab(a)).includes(`later-lines 5 ${FLOOD_LINES}`),
  );
  await nextTab();
  await until(
    "tab B shown for the flood",
    async () => (await activeTab()) === b,
  );
  const quickLogs = join(appData, "logs", "quick connect", "127.0.0.1");
  const floodLog = await until(
    "the whole flood in tab A's log while it is hidden",
    () => {
      // The command is on a line of its own, without a prompt: `later`
      // above printed its text after the prompt, and the shell prompts
      // only after a command.
      const seen = [];
      for (const name of readdirSync(quickLogs)) {
        const file = join(quickLogs, name);
        const size = statSync(file).size;
        seen.push(`${name} ${size} bytes`);
        if (size < FLOOD_BYTES) continue;
        const text = readFileSync(file, "utf8");
        const command = text.includes(`\nlater-lines 5 ${FLOOD_LINES}\n`);
        const end = text.includes(`\nline ${FLOOD_LINES}\n`);
        if (command && end) return { file, size };
        seen[seen.length - 1] += ` (command ${command}, last line ${end})`;
      }
      throw new Error(`no log of ${FLOOD_BYTES} bytes yet: ${seen.join("; ")}`);
    },
    90000,
  );
  if (
    (await activeTab()) !== b ||
    !(await evaluate(`document.querySelector('${slot(a)}').hidden`))
  ) {
    fail("tab A was shown before its log was checked");
  }
  await previousTab();
  await until("the flood's end on tab A's screen", async () =>
    (await screenOfTab(a)).includes(`line ${FLOOD_LINES}`),
  );
  // A hidden terminal parses its output too, so the end above can be there
  // before tab A is shown: wait until it is shown and its terminal holds
  // the keys, or the next keys reach tab B (still focused) or nothing.
  await until(
    "tab A shown after the flood",
    async () => (await activeTab()) === a,
  );
  const terminalOfA = JSON.stringify(`${slot(a)} .terminal textarea`);
  await until("tab A's terminal holding the keys", () =>
    evaluate(
      `document.activeElement === document.querySelector(${terminalOfA})`,
    ),
  );
  step(
    "over 3 MiB sent to a hidden tab was read and logged while it stayed hidden",
  );

  // A bell marks a tab that is not shown, more than output does (#106).
  await type("bell 1\r");
  await until("the bell command echoed", async () =>
    (await screenOfTab(a)).includes("bell 1"),
  );
  await nextTab();
  await until(
    "tab B shown for the bell",
    async () => (await activeTab()) === b,
  );
  await until("tab A marked for its bell", () =>
    exists(`[data-tab="${a}"][data-tab-unseen=bell]`),
  );
  await previousTab();
  await until("tab A shown again", async () => (await activeTab()) === a);
  await until(
    "the bell mark gone once shown",
    async () => !(await exists(`[data-tab="${a}"][data-tab-unseen]`)),
  );
  step(
    "a bell marked a tab that was not shown, and the mark went when it was shown",
  );

  // Renaming a tab, for its session only (#106): the tabs of two sessions
  // to one host tell each other apart.
  const nameOf = (tab) =>
    evaluate(
      `document.querySelector('[data-tab="${tab}"] [data-tab-name]')?.textContent.trim() ?? null`,
    );
  const before = await nameOf(a);
  await mouseClick(evaluate, `[data-tab="${a}"] [data-tab-name]`, {
    double: true,
  });
  await until("the name field", () => exists("[data-tab-rename]"));
  await type("edge-1\r");
  await until("the tab renamed", async () => (await nameOf(a)) === "edge-1");
  if ((await nameOf(b)) !== before) fail("renaming one tab renamed the other");
  if (
    !(await evaluate(
      `document.querySelector('[data-tab="${a}"]').title.includes("127.0.0.1")`,
    ))
  ) {
    fail("the renamed tab's tooltip lost the host");
  }
  // Escape leaves a name as it was; an empty one gives the default back.
  await mouseClick(evaluate, `[data-tab="${a}"] [data-tab-name]`, {
    double: true,
  });
  await until("the name field again", () => exists("[data-tab-rename]"));
  await type("oops");
  await press("Escape", "Escape", 27);
  await until(
    "the field gone",
    async () => !(await exists("[data-tab-rename]")),
  );
  if ((await nameOf(a)) !== "edge-1") fail("Escape changed the name");
  step(
    "a tab was renamed by a double click, for its session only, and Escape left the name (it goes into a window with the session, in the windows stage)",
  );

  // The list of a pane's tabs shows every full name and shows one.
  await clickOn(".pane.active [data-tab-list]");
  await until("the tab list", () => exists("[data-session-actions]"));
  const listed = await evaluate(
    `[...document.querySelectorAll("[data-session-actions] [data-session-action]")].map((entry) => entry.textContent.trim())`,
  );
  // The renamed tab is listed under its own name, the other by the host's.
  if (
    listed.length !== 2 ||
    !listed.some((entry) => entry.startsWith("edge-1")) ||
    !listed.some((entry) => entry.startsWith("127.0.0.1"))
  ) {
    fail(`the tab list does not show both tabs in full: ${json(listed)}`);
  }
  await clickOn(`[data-session-actions] [data-session-action="tab-${b}"]`);
  await until(
    "the list closed",
    async () => !(await exists("[data-session-actions]")),
  );
  await until("the listed tab shown", async () => (await activeTab()) === b);
  step("the pane's tab list showed every name and switched to a tab");
  await clickOn(`[data-tab="${a}"]`);
  await until(
    "tab A shown after the list",
    async () => (await activeTab()) === a,
  );

  // Splitting right moves the shown tab into a new pane beside the other.
  await paneTool(
    evaluate,
    `document.querySelector(".pane.active [data-tab-bar]")`,
    "split-right",
    "the active pane",
  );
  await until("two panes", async () => (await layout()).length === 2);
  let panes = await layout();
  if (
    json(panes.map((p) => p.tabs.map((t) => t.id))) !== json([[b], [a]]) ||
    !panes[1].active
  ) {
    fail(`unexpected panes after splitting: ${json(panes)}`);
  }
  const boxes = await evaluate(`[${a}, ${b}].map((tab) => {
    const box = document.querySelector('.slot[data-tab="' + tab + '"]').getBoundingClientRect();
    return { x: box.x, y: box.y, width: box.width };
  })`);
  if (!(boxes[0].x > boxes[1].x + boxes[1].width - 1)) {
    fail(`the panes are not side by side: ${json(boxes)}`);
  }
  await until("both terminals drawn with WebGL", async () =>
    (await renderers()).every((r) => r.webgl && !r.lost),
  );
  await checkRenderers("two panes");
  // Typing goes to the active pane's session.
  await type("size\r");
  await until("output in the active pane", async () =>
    /size\s*\d+x\d+/.test(await screenOfTab(a)),
  );
  // Splitting a pane with one tab gives an empty pane for a new session.
  // At 800 px the top-right pane has folded its tools and its new-tab
  // button into the "…" button (#100); the tab and the window's buttons
  // stay clickable. Split from its menu. The bar folds once it has measured
  // itself, a moment after the split.
  await until("the top-right pane folded its tools", () =>
    evaluate(
      `!!document.querySelector(".pane.active [data-tab-bar] [data-pane-tools-more]")`,
    ),
  );
  const sideBySide = await foldedToolEntries(
    evaluate,
    `document.querySelector(".pane.active [data-tab-bar]")`,
    "the top-right pane",
  );
  if (
    JSON.stringify(sideBySide) !==
    JSON.stringify([
      "new-tab",
      "join-pane",
      "split-right",
      "split-down",
      "close-pane",
    ])
  )
    fail(`the folded pane actions: ${JSON.stringify(sideBySide)}`);
  if (
    !(await paneTool(
      evaluate,
      `document.querySelector(".pane.active [data-tab-bar]")`,
      "split-down",
      "the active pane",
    ))
  )
    fail("the narrow top-right pane did not fold its tools");
  await until("three panes", async () => (await layout()).length === 3);
  step(
    "at 800 px the top-right pane folded its tools into a menu (new tab, multi-send, split right and down, close pane); the tab and the window's buttons stayed clickable",
  );
  const c = await openSession();
  panes = await layout();
  if (!panes[2].tabs.some((t) => t.id === c)) {
    fail(`the new session is not in the new pane: ${json(panes)}`);
  }
  await screenshot("split-panes");
  step("the window split right and down, each pane showing its own session");

  // The divider between panes (#103): keys, the mouse and a double click
  // move it, and the panes follow. The top-right pane has a least width, so
  // the split is not asked to be even: only that the panes change.
  const divider = "[data-divider=right]";
  const firstPaneWidth = () =>
    evaluate(
      `document.querySelector("${divider}").previousElementSibling.getBoundingClientRect().width`,
    );
  const dividerRatio = () =>
    evaluate(
      `Number(document.querySelector("${divider}").getAttribute("aria-valuenow"))`,
    );
  const keyDivider = (key) =>
    evaluate(
      `document.querySelector("${divider}").dispatchEvent(new KeyboardEvent("keydown", { key: ${json(key)}, bubbles: true }))`,
    );
  const evenWidth = await firstPaneWidth();
  if ((await dividerRatio()) !== 50) fail("the split did not start even");
  // One key at a time, each answered by the core before the next.
  for (let i = 1; i <= 5; i += 1) {
    await keyDivider("ArrowLeft");
    await until(`key ${i} moved the divider to ${50 - 2 * i}%`, async () => {
      return (await dividerRatio()) === 50 - 2 * i;
    });
  }
  await until("the first pane got narrower", async () => {
    return (await firstPaneWidth()) < evenWidth - 20;
  });
  const afterKeys = await firstPaneWidth();
  await mouseClick(evaluate, divider, { double: true });
  await until("a double click evened the panes", async () => {
    return (
      (await dividerRatio()) === 50 && (await firstPaneWidth()) > afterKeys + 20
    );
  });
  // A drag with the mouse: the first pane follows the pointer, and the core
  // keeps the ratio.
  await drag(divider, divider, -120);
  await until("the divider followed the mouse", async () => {
    const width = await firstPaneWidth();
    return width < evenWidth - 80 && (await dividerRatio()) < 45;
  });
  const dragged = await dividerRatio();
  await mouseClick(evaluate, divider, { double: true });
  await until("evened again", async () => (await dividerRatio()) === 50);
  step(
    `the divider between panes moved by the arrow keys and by the mouse (to ${dragged}%), and a double click evened the panes`,
  );

  // The window's buttons (#80) end the top-right pane's bar, cover no tab,
  // and only the bars at the window's top drag it.
  const frame = await evaluate(`(() => {
    const bar = (pane) => document.querySelector('[data-tab-bar="' + pane + '"]');
    const controls = [...document.querySelectorAll("[data-window-control]")];
    // What shows of each tab: clipped by its tab strip, which scrolls.
    const tabs = [...document.querySelectorAll("[data-tab-bar] [data-tab]")]
      .map((tab) => {
        const box = tab.getBoundingClientRect();
        const strip = tab.closest("[role=tablist]").getBoundingClientRect();
        const left = Math.max(box.left, strip.left);
        const right = Math.min(box.right, strip.right);
        return { left, right, top: box.top, bottom: box.bottom, width: Math.max(0, right - left) };
      });
    const overlaps = controls.some((control) => {
      const box = control.getBoundingClientRect();
      return tabs.some((tab) => tab.left < box.right && box.left < tab.right && tab.top < box.bottom && box.top < tab.bottom);
    });
    return {
      where: controls.map((control) => Number(control.closest("[data-tab-bar]")?.dataset.tabBar)),
      overlaps,
      // Each pane's shown tab stays readable, and the buttons stay inside
      // the window, however narrow the pane.
      narrowest: Math.min(...tabs.map((tab) => Math.round(tab.width))),
      outside: controls.filter((control) => control.getBoundingClientRect().right > window.innerWidth + 0.5).length,
      drag: ${json(panes.map((p) => p.pane))}.map((pane) => bar(pane).dataset.tauriDragRegion ?? null),
    };
  })()`);
  if (
    json(frame.where) !== json([panes[1].pane, panes[1].pane, panes[1].pane]) ||
    frame.overlaps ||
    frame.narrowest < 45 ||
    frame.outside > 0 ||
    json(frame.drag) !== json(["deep", "deep", null])
  ) {
    fail(`the window's frame over split panes: ${json(frame)}`);
  }
  step(
    "with panes side by side, the window's buttons end the top-right pane's bar, cover no tab, and the pane below has neither buttons nor a drag region",
  );
  // At its narrowest, with the side view open and folded (#120), the
  // three panes kept.
  {
    const sideShown = () =>
      evaluate(`!!document.querySelector("[data-side-view]")`);
    const toggleSide = async () => {
      const before = await sideShown();
      await pressIn(devtools, "B", "KeyB", 66, CTRL | SHIFT);
      await until(
        "the side view folded or back",
        async () => (await sideShown()) !== before,
      );
    };
    const widths = {};
    for (const round of [0, 1]) {
      const open = await sideShown();
      widths[open ? "open" : "folded"] = await narrowFrame(
        evaluate,
        `the main window with three panes, the side view ${open ? "open" : "folded"}`,
        480,
      );
      if ((await layout()).length !== 3) fail("the narrow window lost a pane");
      if (round === 0) await toggleSide();
    }
    await toggleSide();
    step(
      `at its narrowest (${widths.open} px) with three panes, the side view open and folded, the main window's three buttons stayed whole inside it at its top right, over nothing, beside an empty part that drags it, and Maximize and Restore answered`,
    );
  }

  // A tab dragged into another pane moves there; its old pane, now empty,
  // goes. The terminal (and its session) move with it. The drag aims at
  // where the panes are when it starts: after the window was narrowed and
  // widened again and the side view folded and opened, wait until they
  // stay where they are (the one picture of this step failing, on #206,
  // showed all three panes still there, nothing moved).
  {
    const placed = () =>
      evaluate(`JSON.stringify([...document.querySelectorAll(".pane, [data-tab], [data-new-tab]")].map((element) => {
        const box = element.getBoundingClientRect();
        return [Math.round(box.x), Math.round(box.y), Math.round(box.width), Math.round(box.height)];
      }))`);
    let last = await placed();
    let since = Date.now();
    await until("the panes at rest", async () => {
      const now = await placed();
      if (now !== last) {
        last = now;
        since = Date.now();
      }
      return Date.now() - since >= 400;
    });
  }
  await drag(
    `[data-tab="${c}"]`,
    `.pane[data-pane="${panes[0].pane}"] [data-new-tab]`,
  );
  await until("the tab moved into the first pane", async () => {
    const now = await layout();
    return (
      now.length === 2 &&
      json(now[0].tabs.map((t) => t.id)) === json([b, c]) &&
      now[0].active
    );
  });
  if (!(await screenOfTab(c)).includes("test-ssh$")) {
    fail("the moved tab lost its terminal");
  }
  await checkRenderers("after moving a tab");
  step("a tab moved into another pane, keeping its session");

  // A lost WebGL context is recovered from.
  await evaluate(`document.querySelector('${slot(c)} .xterm-screen canvas:not(.xterm-link-layer)')
    .getContext("webgl2").getExtension("WEBGL_lose_context").loseContext()`);
  await until("the WebGL renderer back after a lost context", async () =>
    (await renderers()).some((r) => r.tab === c && r.webgl && !r.lost),
  );
  await type("size\r");
  await until("output after the lost context", async () =>
    /size\s*\d+x\d+/.test(await screenOfTab(c)),
  );
  step("the terminal recovered from a lost WebGL context");

  // Questions about one tab cover only its pane (#74). `within(dialog,
  // tab)`: the dialog lies over the tab's slot and not over `a`'s pane.
  const placedOver = (dialog, tab) =>
    evaluate(`(() => {
      const card = document.querySelector(${json(dialog)});
      if (!card) return null;
      const box = card.getBoundingClientRect();
      const own = document.querySelector('.slot[data-tab="${tab}"]').getBoundingClientRect();
      const other = document.querySelector('.slot[data-tab="${a}"]').getBoundingClientRect();
      const inside = box.left >= own.left - 1 && box.right <= own.right + 1 &&
        box.top >= own.top - 1 && box.bottom <= own.bottom + 1;
      const overlaps = box.left < other.right && box.right > other.left &&
        box.top < other.bottom && box.bottom > other.top;
      return { inside, overlaps, pane: card.closest("[data-pane-dialog]")?.dataset.paneDialog ?? null };
    })()`);
  const cPane = String((await layout())[0].pane);

  // A paste confirmation dims only its pane: the terminal in the other
  // pane still takes typing while it is open; Escape cancels it.
  await evaluate(
    `document.querySelector(${json(`${slot(c)} .terminal textarea`)}).focus()`,
  );
  writeClipboard("pane-one\npane-two\n");
  await press("V", "KeyV", 86, CTRL | SHIFT);
  await until("the paste question over its pane", () =>
    exists(`${slot(c)} [data-paste-confirm]`),
  );
  const pastePlace = await placedOver(`${slot(c)} [data-paste-confirm]`, c);
  if (!pastePlace.inside || pastePlace.overlaps) {
    fail(
      `the paste question is not over its own pane only: ${json(pastePlace)}`,
    );
  }
  await screenshot("paste-over-its-pane");
  await evaluate(
    `document.querySelector(${json(`${slot(a)} .terminal textarea`)}).focus()`,
  );
  await type("size\r");
  await until("typing in the other pane during the paste question", async () =>
    /size\s*\d+x\d+[\s\S]*size\s*\d+x\d+/.test(await screenOfTab(a)),
  );
  if (!(await exists(`${slot(c)} [data-paste-confirm]`))) {
    fail("typing in another pane cancelled the paste question");
  }
  await evaluate(
    `document.querySelector(${json(`${slot(c)} [data-paste=cancel]`)}).focus()`,
  );
  await press("Escape", "Escape", 27, 0);
  await until(
    "the paste question cancelled by Escape",
    async () => !(await exists(`${slot(c)} [data-paste-confirm]`)),
  );
  if ((await screenOfTab(c)).includes("pane-one")) {
    fail("a cancelled paste reached the device");
  }
  step(
    "a paste question covered only its pane; the other pane took typing meanwhile; Escape cancelled it",
  );

  // Closing a tab with a live session asks first, over its pane; Cancel
  // keeps it, and so does Escape.
  await clickOn(`[data-tab="${c}"] [data-tab-close]`);
  await until("the close confirmation", () => exists("[data-confirm-close]"));
  const closePlace = await placedOver("[data-confirm-close] form", c);
  if (!closePlace.inside || closePlace.overlaps || closePlace.pane !== cPane) {
    fail(`the close question is not over its pane: ${json(closePlace)}`);
  }
  await screenshot("close-confirmation");
  await press("Escape", "Escape", 27, 0);
  await until(
    "the close question cancelled by Escape",
    async () => !(await exists("[data-confirm-close]")),
  );
  if (!(await allTabs()).some((t) => t.id === c)) fail("Escape closed the tab");
  await clickOn(`[data-tab="${c}"] [data-tab-close]`);
  await confirmClose("cancel");
  if (!(await allTabs()).some((t) => t.id === c)) fail("Cancel closed the tab");
  // The shortcut from the terminal (the focus may still be returning
  // from the question's Cancel).
  await evaluate(
    `document.querySelector(${json(`${slot(c)} .terminal textarea`)}).focus()`,
  );
  await press("W", "KeyW", 87, CTRL | SHIFT);
  await confirmClose("close");
  await until("the tab closed", async () =>
    (await allTabs()).every((t) => t.id !== c),
  );
  step(
    "closing a live session's tab asked for confirmation (Ctrl+Shift+W too)",
  );

  // Closing a pane gives its tabs to the pane beside it.
  await paneTool(
    evaluate,
    `document.querySelector('.pane[data-pane="${(await layout())[1].pane}"] [data-tab-bar]')`,
    "close-pane",
    "the second pane",
  );
  await until("one pane with both tabs", async () => {
    const now = await layout();
    return now.length === 1 && now[0].tabs.length === 2;
  });
  step("closing a pane moved its tabs into the other");

  // Twenty sessions at once, each drawn when shown; only the visible one
  // has a WebGL context.
  while ((await allTabs()).length < 20) await openSession();
  const twenty = (await allTabs()).map((t) => t.id);
  for (const tab of twenty) {
    await clickOn(`[data-tab="${tab}"]`);
    await until(`tab ${tab} shown`, async () => (await activeTab()) === tab);
    await type("size\r");
    await until(`tab ${tab}'s output`, async () =>
      /size\s*\d+x\d+/.test(await screenOfTab(tab)),
    );
    await checkRenderers(`twenty sessions, tab ${tab}`);
  }
  if ((await allTabs()).some((t) => t.state !== "connected")) {
    fail(`not every session stayed connected: ${json(await allTabs())}`);
  }
  await screenshot("twenty-sessions");
  step("twenty sessions were open at once, each rendering when shown");
}

// Multi-send (#35), on three of the sessions tabsAndPanes left open: two
// join the group (header button, Ctrl+Shift+M), what is typed in one
// reaches both (also the hidden one) and not the third; a disconnected
// member is marked and skipped, and receives again after reconnecting;
// ending the group makes typing local again. Safety (#36): a production
// session (and a pane holding one) asks before joining, Cancel focused; a
// multi-line paste asks once for the whole group, then reaches every
// member; a snippet is filled with each member's own values.
export async function multiSend({
  evaluate,
  devtools,
  doubleClick,
  fillForm,
  text,
  status,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const CTRL = 2;
  const SHIFT = 8;
  const pasteKeys = async () => {
    const event = {
      key: "V",
      code: "KeyV",
      windowsVirtualKeyCode: 86,
      modifiers: CTRL | SHIFT,
    };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  const press = async (key, code, windowsVirtualKeyCode, modifiers) => {
    const event = { key, code, windowsVirtualKeyCode, modifiers };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  const toggleShortcut = async () => {
    const event = {
      key: "M",
      code: "KeyM",
      windowsVirtualKeyCode: 77,
      modifiers: CTRL | SHIFT,
    };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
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
  // Each tab's id, state and multi-send marker, in order.
  const tabs = () =>
    evaluate(`[...document.querySelectorAll("[role=tab]")].map((tab) => ({
      id: Number(tab.dataset.tab),
      state: tab.dataset.tabState,
      member: tab.dataset.multiSend ?? null,
      label: !!tab.querySelector("[data-tab-multi-send]"),
    }))`);
  const tabOf = async (id) => (await tabs()).find((tab) => tab.id === id);
  const slot = (tab) => `.slot[data-tab="${tab}"]`;
  const screenOfTab = (tab) => screenOf(evaluate, slot(tab));
  const show = async (tab) => {
    await clickOn(`[data-tab="${tab}"]`);
    await until(`tab ${tab} shown`, () => exists(`${slot(tab)}[data-active]`));
  };
  // A line the scripted shell echoes, as a command of its own.
  const ran = async (tab, word) =>
    new RegExp(`\\$ ${word}\\s*(\\n|$)`).test(await screenOfTab(tab));
  const barSize = (tab) =>
    evaluate(
      `document.querySelector(${json(`${slot(tab)} [data-multi-send-bar]`)})?.dataset.groupSize ?? null`,
    );
  const focusTerminal = (tab) =>
    evaluate(
      `document.querySelector(${json(`${slot(tab)} .terminal textarea`)}).focus()`,
    );
  // A shell command's answer or its refusal, as this page gets it.
  const invokeResult = async (command, args) => {
    await evaluate(`(() => {
      window.__smokeResult = null;
      window.__TAURI_INTERNALS__
        .invoke(${json(command)}, ${json(args)})
        .then((value) => (window.__smokeResult = { value: value ?? null }), (error) => (window.__smokeResult = { error: String(error) }));
    })()`);
    return until(`the answer to ${command}`, () =>
      evaluate(`window.__smokeResult`),
    );
  };
  // The message the window shows in its Hosts view, if any.
  const editError = () =>
    evaluate(`document.querySelector(".edit-error span")?.textContent ?? null`);
  // Shows each of `tabs` (held output is written once shown) and fails if
  // `word` reached it.
  const reachedNone = async (tabs, word, what) => {
    for (const tab of tabs) {
      await show(tab);
      await sleep(300);
      if ((await screenOfTab(tab)).includes(word)) {
        fail(`${what}: it reached tab ${tab}`);
      }
    }
  };

  const [a, b, c] = (await tabs()).map((tab) => tab.id);
  if (c === undefined) fail("multiSend needs three open sessions");
  if ((await tabs()).some((tab) => tab.member !== null)) {
    fail("a tab is in a multi-send group before any joined");
  }

  // The session header's button adds its tab; Ctrl+Shift+M (with the
  // terminal focused) adds the next one.
  await show(a);
  await sessionAction(evaluate, "multi-send", slot(a));
  await until("the first member's marker", async () => {
    const tab = await tabOf(a);
    return tab.member === "receiving" && tab.label;
  });
  if ((await barSize(a)) !== "1") fail("the bar does not count one member");
  await show(b);
  await evaluate(
    `document.querySelector(${json(`${slot(b)} .terminal textarea`)}).focus()`,
  );
  await toggleShortcut();
  await until(
    "both members counted",
    async () => (await barSize(a)) === "2" && (await barSize(b)) === "2",
  );
  const marked = await tabs();
  if (
    marked.find((t) => t.id === b).member !== "receiving" ||
    marked.find((t) => t.id === c).member !== null ||
    (await exists(`${slot(c)} [data-multi-send-bar]`))
  ) {
    fail(`unexpected multi-send markers: ${json(marked)}`);
  }
  await screenshot("multi-send-group");
  step(
    "two tabs joined the multi-send group (header button, Ctrl+Shift+M), marked on their tabs and terminals",
  );

  // The group is impossible to miss (#117): the status line says it, every
  // member's terminal has the multi-send frame (and the outsider none), and
  // the list names the members, with Leave for each.
  const statusGroup = () =>
    evaluate(`(() => {
      const item = document.querySelector("[data-status-group]");
      return item ? item.textContent.trim() : null;
    })()`);
  await until(
    "the status line's multi-send item",
    async () =>
      (await statusGroup()) === "Multi-send: 2 sessions, 0 production",
  );
  for (const member of [a, b]) {
    if (!(await exists(`${slot(member)} .group-frame`)))
      fail(`the member in tab ${member} has no multi-send frame`);
  }
  if (await exists(`${slot(c)} .group-frame`))
    fail("the tab outside the group has the multi-send frame");
  if (await exists("[data-group-warning]"))
    fail("a group of lab devices warns about production");
  await clickOn("[data-status-group]");
  await until("the list of members", () => exists("[data-group-list]"));
  const listed = await evaluate(
    `[...document.querySelectorAll("[data-group-member]")].map((row) => row.dataset.groupLink)`,
  );
  if (json(listed) !== json(["connected", "connected"]))
    fail(`the list of members shows ${json(listed)}`);
  await screenshot("multi-send-list");
  // Leave takes a member out (the last to join, b), from the list.
  await evaluate(
    `[...document.querySelectorAll("[data-group-leave]")].at(-1).click()`,
  );
  await until(
    "b left from the list",
    async () =>
      (await tabOf(b)).member === null &&
      (await statusGroup()) === "Multi-send: 1 session, 0 production",
  );
  await pressKey(evaluate, "Escape");
  await until(
    "the list closed",
    async () => !(await exists("[data-group-list]")),
  );
  await show(b);
  await focusTerminal(b);
  await toggleShortcut();
  await until(
    "b joined again",
    async () =>
      (await statusGroup()) === "Multi-send: 2 sessions, 0 production",
  );
  step(
    "the status line said Multi-send: 2 sessions, 0 production; both members had the frame and the outsider none; the list named the members and Leave took one out",
  );

  // Typed in b: a (hidden) gets it too, c does not.
  await type("multisend1\r");
  await until("the typing in the member typed in", () => ran(b, "multisend1"));
  await show(a);
  await until("the typing in the hidden member", () => ran(a, "multisend1"));
  await show(c);
  await sleep(300);
  if (await ran(c, "multisend1")) fail("the tab outside the group got it");
  step("typing in one member reached every member, hidden ones too, only them");

  // A disconnected member is marked and skipped; reconnected, it receives.
  await show(a);
  await sessionAction(evaluate, "disconnect", slot(a));
  await until(
    "the disconnected member marked",
    async () =>
      (await tabOf(a)).member === "not-receiving" &&
      (await exists(`${slot(a)} [data-not-receiving]`)),
  );
  await checkHeaderLine(evaluate, slot(a), [
    "[data-multi-send-bar] [data-not-receiving]",
  ]);
  await screenshot("multi-send-not-receiving");
  await show(b);
  await type("multisend2\r");
  await until("the typing in the connected member", () => ran(b, "multisend2"));
  await show(a);
  await sleep(300);
  if (await ran(a, "multisend2")) fail("the disconnected member got input");
  await type("\r");
  await until(
    "the member reconnected and receiving",
    async () => (await tabOf(a)).member === "receiving",
  );
  await until("the reconnected member's prompt", async () =>
    /reconnecting[\s\S]*test-ssh\$ *$/.test((await screenOfTab(a)).trimEnd()),
  );
  await type("multisend3\r");
  await until("the typing from the reconnected member", () =>
    ran(a, "multisend3"),
  );
  await show(b);
  await until("that typing in the other member", () => ran(b, "multisend3"));
  step(
    "a disconnected member was marked and skipped, and received again after reconnecting",
  );

  // A member that reconnects while a line is being typed waits for the next
  // line, and its header says so (#118): it never gets the tail of a
  // command (`ip route` for `no ip route`).
  await show(a);
  await sessionAction(evaluate, "disconnect", slot(a));
  await until(
    "the member disconnected before the line",
    async () => (await tabOf(a)).member === "not-receiving",
  );
  await show(b);
  await type("multisend4");
  await show(a);
  await type("\r");
  await until(
    "the member reconnected in the middle of the line",
    async () => (await tabOf(a)).member === "receiving",
  );
  await show(b);
  await type("Z");
  await show(a);
  await until("the waiting-for-the-next-line note", () =>
    exists(`${slot(a)} [data-waiting-for-line]`),
  );
  await screenshot("multi-send-waiting-for-line");
  await show(b);
  await type("\r");
  await until("the line run in the member that began it", () =>
    ran(b, "multisend4Z"),
  );
  await show(a);
  await sleep(500);
  if (await ran(a, "multisend4Z")) fail("the member got the tail of a line");
  await until(
    "the note gone once the line is over",
    async () => !(await exists(`${slot(a)} [data-waiting-for-line]`)),
  );
  await until("the reconnected member's prompt", async () =>
    /test-ssh\$ *$/.test((await screenOfTab(a)).trimEnd()),
  );
  await type("multisend5\r");
  await until("the next line in the member that waited", () =>
    ran(a, "multisend5"),
  );
  await show(b);
  await until("the next line in the other member", () => ran(b, "multisend5"));
  step(
    "a member that reconnected mid-line said it waited for the next line, got none of the tail, and received the next line",
  );

  // A production session asks before it joins, with Cancel focused; so
  // does adding its pane, naming it.
  const prodFile = join(workspace, "ms-prod.yaml");
  writeFileSync(
    prodFile,
    `address: 127.0.0.1\nport: ${SSH_PORT}\nenvironment: production\npaste_line_delay: 300\n`,
  );
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  const savedClipboard = readClipboard();
  try {
    const host = '[data-host="ms-prod.yaml"]';
    await until("the production host in the tree", () => exists(host));
    await doubleClick(host);
    await until("the credentials prompt", async () =>
      (await text("main h2")).includes("ms-prod"),
    );
    await fillForm({ username: USERNAME, password: PASSWORD });
    await until(
      "the production session connected",
      async () => (await status()) === "Connected",
    );
    const d = Number(
      await evaluate(`document.querySelector("${SHOWN_SESSION}").dataset.tab`),
    );
    await until("the production session's prompt", async () =>
      (await screenOfTab(d)).includes("test-ssh$"),
    );
    const joinQuestion = () =>
      evaluate(`(() => {
        const card = document.querySelector("[data-confirm-join]");
        return card && {
          count: card.dataset.joinCount,
          production: [...card.querySelectorAll("[data-join-production]")].map((li) => li.dataset.joinProduction),
          focused: document.activeElement?.dataset.join ?? null,
          pane: card.closest("[data-pane-dialog]")?.dataset.paneDialog ?? null,
        };
      })()`);
    const groupSize = async () =>
      (await tabs()).filter((tab) => tab.member !== null).length;

    const pane = await evaluate(
      `document.querySelector(${json(slot(d))}).dataset.pane`,
    );

    // The shell itself refuses a production session's join that does not
    // say its question was answered (#123), by the tab or by its pane.
    for (const edit of [
      { kind: "joinGroup", tab: d, confirmed: false },
      { kind: "joinPane", pane: Number(pane), confirmed: false },
    ]) {
      const refused = await invokeResult("layout_edit", { edit });
      if (!refused.error?.includes("production session")) {
        fail(
          `an unconfirmed ${edit.kind} of a production session gave ${json(refused)}`,
        );
      }
    }
    if ((await tabOf(d)).member !== null || (await groupSize()) !== 2) {
      fail("a refused join changed the group");
    }
    step(
      "the shell refused a production session's join (tab and pane) that did not say its question was answered",
    );

    await paneTool(
      evaluate,
      `document.querySelector('.pane[data-pane="${pane}"] [data-tab-bar]')`,
      "join-pane",
      `pane ${pane}`,
    );
    const paneAsked = await until("the pane's join question", joinQuestion);
    if (
      json(paneAsked.production) !== json(["ms-prod"]) ||
      Number(paneAsked.count) < 2 ||
      paneAsked.focused !== "cancel" ||
      paneAsked.pane !== String(pane)
    ) {
      fail(`the pane's join question shows ${json(paneAsked)}`);
    }
    await clickOn("[data-join=cancel]");
    await until("the question gone", async () => !(await joinQuestion()));
    if ((await groupSize()) !== 2)
      fail("a cancelled pane join changed the group");

    await sessionAction(evaluate, "multi-send", slot(d));
    const asked = await until("the production join question", joinQuestion);
    if (
      json(asked) !==
      json({
        count: "1",
        production: ["ms-prod"],
        focused: "cancel",
        pane: String(pane),
      })
    ) {
      fail(`the production join question shows ${json(asked)}`);
    }
    await screenshot("multi-send-production-join");
    // Escape cancels it, as Cancel does.
    await evaluate(`document.querySelector("[data-join=cancel]").focus()`);
    await press("Escape", "Escape", 27, 0);
    await until("the question gone", async () => !(await joinQuestion()));
    if ((await tabOf(d)).member !== null)
      fail("Cancel added the production tab");
    await sessionAction(evaluate, "multi-send", slot(d));
    await until("the production join question", joinQuestion);
    await clickOn("[data-join=join]");
    await until(
      "the production member",
      async () => (await tabOf(d)).member === "receiving",
    );
    step(
      "a production session (and its pane) asked before joining, Cancel focused; Cancel kept it out, Add joined it",
    );

    // The frame cannot pass for the production border, and both show
    // together; the terminal being typed in says the group holds production
    // (#117).
    await until("the status line counts the production member", async () =>
      /, 1 production$/.test((await statusGroup()) ?? ""),
    );
    await show(d);
    await focusTerminal(d);
    await until("the warning in the production member", () =>
      exists(`${slot(d)} [data-group-warning]`),
    );
    const frames = await evaluate(`(() => {
      const session = document.querySelector(${json(`${slot(d)} .session`)});
      const frame = session.querySelector(".group-frame");
      const own = getComputedStyle(document.querySelector("[data-production-frame].on"));
      const dashed = getComputedStyle(frame);
      return {
        environment: session.dataset.environment,
        edge: own.borderTopWidth + " " + own.borderTopStyle,
        frame: dashed.borderTopWidth + " " + dashed.borderTopStyle,
        edgeColor: own.borderTopColor,
        frameColor: dashed.borderTopColor,
        warning: session.querySelector("[data-group-warning]").textContent.replace(/\\s+/g, " ").trim(),
      };
    })()`);
    if (
      frames.environment !== "production" ||
      frames.edge !== "3px solid" ||
      frames.frame !== "2px dashed" ||
      frames.edgeColor === frames.frameColor ||
      !/production device/.test(frames.warning)
    )
      fail(`the production member's frames are ${json(frames)}`);
    await screenshot("multi-send-production-frame");
    // Typed in a lab member, the group still says it.
    await show(b);
    await focusTerminal(b);
    await until("the warning in a lab member", () =>
      exists(`${slot(b)} [data-group-warning]`),
    );
    await clickOn("[data-status-group]");
    await until("the list of members", () => exists("[data-group-list]"));
    const marked = await evaluate(
      `[...document.querySelectorAll("[data-group-member-production=true]")].map((row) => row.dataset.groupMember)`,
    );
    if (json(marked) !== json(["ms-prod"]))
      fail(`the list marks ${json(marked)} as production`);
    await pressKey(evaluate, "Escape");
    await until(
      "the list closed",
      async () => !(await exists("[data-group-list]")),
    );
    await show(d);
    step(
      "with a production member the status line counted it, its terminal showed the dashed frame inside the solid production edge, the focused terminals said the group holds production, and the list marked it",
    );

    // A member's own shortcuts stay its own: Ctrl+C with a selection
    // copies (no ^C reaches any member), Ctrl+Shift+F searches it alone.
    await show(b);
    await focusTerminal(b);
    await evaluate(
      `document.querySelector(${json(`${slot(b)} .terminal`)}).xterm.selectAll()`,
    );
    writeClipboard("nothing copied yet");
    await press("c", "KeyC", 67, CTRL);
    await until("the selection copied", () =>
      readClipboard().includes("multisend"),
    );
    await press("F", "KeyF", 70, CTRL | SHIFT);
    await until("the member's search bar", () =>
      exists(`${slot(b)} [data-terminal-search]`),
    );
    if (
      (await exists(`${slot(a)} [data-terminal-search]`)) ||
      (await exists(`${slot(d)} [data-terminal-search]`))
    ) {
      fail("the search opened in another member too");
    }
    await press("Escape", "Escape", 27, 0);
    await until(
      "the search bar closed",
      async () => !(await exists(`${slot(b)} [data-terminal-search]`)),
    );
    await focusTerminal(b);
    await type("mslocal\r");
    const interrupted = /\^C[^\n]*\n[^\n]*\$ mslocal/;
    for (const tab of [b, a, d]) {
      await show(tab);
      await until(`the typing in tab ${tab}`, () => ran(tab, "mslocal"));
      if (interrupted.test(await screenOfTab(tab))) {
        fail(`the copy's Ctrl+C reached tab ${tab}`);
      }
    }
    step(
      "in a member, Ctrl+C with a selection copied and reached no device, and the search opened in that member only",
    );

    // A paste begun in a tab outside the group stays that tab's when the
    // tab joins while the paste is asked about (#123): Send then pastes
    // into it alone, and no member gets a line.
    await show(c);
    await focusTerminal(c);
    writeClipboard("ms-alone-one\nms-alone-two\n");
    await pasteKeys();
    const alone = `${slot(c)} [data-paste-confirm]`;
    await until("the paste question in the tab outside", () => exists(alone));
    if (await exists(`${alone}[data-paste-members]`)) {
      fail("a paste outside the group was asked about as the group's");
    }
    await toggleShortcut();
    await until(
      "the tab joined while its paste is asked about",
      async () => (await tabOf(c)).member === "receiving",
    );
    await clickOn(`${slot(c)} [data-paste=send]`);
    await until("the paste in its own tab", async () => {
      const shown = await screenOfTab(c);
      return (
        shown.includes("$ ms-alone-one") && shown.includes("$ ms-alone-two")
      );
    });
    await reachedNone([a, b, d], "ms-alone", "a paste begun outside the group");
    await show(c);
    await focusTerminal(c);
    await toggleShortcut();
    await until(
      "the tab out of the group again",
      async () => (await tabOf(c)).member === null,
    );
    step(
      "a paste begun outside the group, its tab joining while it was asked about, reached that tab alone",
    );

    // A multi-line paste in one member asks once for the whole group, as
    // for production, naming every member; then each member gets it.
    await show(b);
    await evaluate(
      `document.querySelector(${json(`${slot(b)} .terminal textarea`)}).focus()`,
    );
    writeClipboard("ms-one\nms-two\n");
    await pasteKeys();
    const pasteQuestion = () =>
      evaluate(`(() => {
        const cards = document.querySelectorAll("[data-paste-confirm]");
        const card = document.querySelector(${json(`${slot(b)} [data-paste-confirm]`)});
        return card && {
          cards: cards.length,
          environment: card.dataset.pasteConfirm,
          members: card.dataset.pasteMembers,
          lines: card.querySelector("[data-paste-lines]").dataset.pasteLines,
          names: [...card.querySelectorAll("[data-paste-member]")].map((li) => li.dataset.pasteMember),
          text: card.querySelector("[data-paste-text]").textContent.replace(/\\r\\n/g, "\\n"),
          focused: document.activeElement?.dataset.paste ?? null,
          overPane: (() => {
            const box = card.getBoundingClientRect();
            const own = card.closest(".slot").getBoundingClientRect();
            return box.left >= own.left - 1 && box.right <= own.right + 1 &&
              box.top >= own.top - 1 && box.bottom <= own.bottom + 1;
          })(),
        };
      })()`);
    const names = await evaluate(
      `Object.fromEntries([${[a, b, d].join(",")}].map((tab) => [tab, document.querySelector('[data-tab-bar] [data-tab="' + tab + '"]').textContent.trim()]))`,
    );
    const pasted = await until("the group's paste question", pasteQuestion);
    if (
      pasted.cards !== 1 ||
      pasted.environment !== "production" ||
      pasted.members !== "3" ||
      pasted.lines !== "2" ||
      pasted.names.length !== 3 ||
      !pasted.names.includes("ms-prod") ||
      pasted.text !== "ms-one\nms-two\n" ||
      pasted.focused !== "cancel" ||
      !pasted.overPane
    ) {
      fail(`the group's paste question shows ${json(pasted)} (${json(names)})`);
    }
    await screenshot("multi-send-paste");
    await clickOn(`${slot(b)} [data-paste=send]`);
    // Every member has the lines, shown or not.
    for (const tab of [b, a, d]) {
      await show(tab);
      await until(`the pasted lines in tab ${tab}`, async () => {
        const shown = await screenOfTab(tab);
        if (shown.includes("$ ms-one") && shown.includes("$ ms-two"))
          return true;
        // Said if it times out: whether nothing came, or half of it.
        throw new Error(`the tab shows ${json(shown.trimEnd().slice(-300))}`);
      });
    }
    await show(c);
    await sleep(300);
    if ((await screenOfTab(c)).includes("ms-one")) {
      fail("the tab outside the group got the paste");
    }
    step(
      "a multi-line paste in one member asked once (production, every member listed), then reached every member",
    );

    // The group changing while a group paste is asked about (a member
    // leaving, here from outside this page's own edits, as another window
    // would) closes the question and calls the paste off, saying so
    // (#123): nobody gets it.
    await show(b);
    await focusTerminal(b);
    writeClipboard("ms-off-one\nms-off-two\n");
    await pasteKeys();
    const offered = await until("the group's paste question", pasteQuestion);
    if (offered.members !== "3") {
      fail(`the group's paste question shows ${json(offered)}`);
    }
    const left = await invokeResult("layout_edit", {
      edit: { kind: "leaveGroup", tab: a },
    });
    if (left.error !== undefined)
      fail(`a member could not leave: ${left.error}`);
    await until("the question closed", async () => !(await pasteQuestion()));
    const calledOff = await until("the paste called off, said", editError);
    if (
      !calledOff.startsWith("Cannot paste to the multi-send group:") ||
      !calledOff.includes("changed") ||
      !calledOff.includes("nothing was pasted")
    ) {
      fail(`the called-off paste said ${json(calledOff)}`);
    }
    await screenshot("multi-send-paste-called-off");
    await reachedNone([b, a, d, c], "ms-off", "a called-off group paste");
    // Said whichever side view is shown (#666): with one that does not show
    // it itself, at the bottom of the window.
    await showSideView(evaluate, "credentials");
    const notice = await until("the called-off paste said at the bottom", () =>
      evaluate(
        `document.querySelector("[data-edit-error][role=alert] span")?.textContent ?? null`,
      ),
    );
    if (notice !== calledOff)
      fail(`beside the Credentials view the window says ${json(notice)}`);
    await screenshot("edit-error-notice");
    await clickOn('[data-edit-error] [aria-label="Dismiss"]');
    await until("the notice dismissed", () =>
      evaluate(`!document.querySelector("[data-edit-error]")`),
    );
    await showSideView(evaluate, "hosts");
    if ((await editError()) !== null)
      fail("a dismissed notice is still in the Hosts view");
    await show(a);
    await sessionAction(evaluate, "multi-send", slot(a));
    await until(
      "the member back in the group",
      async () =>
        (await tabOf(a)).member === "receiving" && (await groupSize()) === 3,
    );
    step(
      "the group changing while a group paste was asked about closed the question and called the paste off, saying so; nobody got it",
    );

    // A snippet is filled per member: the production host gives its own
    // name; the quick connects have none, so it is asked once, for both.
    writeFileSync(snippetsFile, "Who: who-{{name}}\n");
    await showSideView(evaluate, "snippets");
    await until("the snippet in the panel", () =>
      exists('[data-snippet="Who"]'),
    );
    await show(b);
    await clickOn('[data-snippet="Who"]');
    const variables = await until("the variables asked for", () =>
      evaluate(`(() => {
        const dialog = document.querySelector("${SHOWN_SESSION} [data-snippet-variables]");
        return dialog && [...dialog.querySelectorAll("[data-variable]")].map((i) => i.dataset.variable);
      })()`),
    );
    if (json(variables) !== json(["name"])) {
      fail(`the group snippet asked for ${json(variables)}`);
    }
    await fillForm(
      { "variable-0": "quick" },
      `${SHOWN_SESSION} [data-snippet-variables] form`,
    );
    // A line with its line break asks a group with a production member (#113).
    await show(b);
    await until("the group snippet's question", () =>
      exists(`${slot(b)} [data-paste=send]`),
    );
    await clickOn(`${slot(b)} [data-paste=send]`);
    for (const tab of [b, a]) {
      await show(tab);
      await until(`the answer in tab ${tab}`, async () =>
        (await screenOfTab(tab)).includes("$ who-quick"),
      );
    }
    await show(d);
    await until("the production member's own value", async () =>
      (await screenOfTab(d)).includes("$ who-ms-prod"),
    );
    if ((await screenOfTab(d)).includes("who-quick")) {
      fail("the production member got the answer instead of its own name");
    }
    await showSideView(evaluate, "hosts");
    step(
      "a snippet sent to the group was filled per member; the missing variable was asked once",
    );

    // The production tab goes, with its host.
    await clickOn(`[data-tab="${d}"] [data-tab-close]`);
    await until("the close question", () => exists("[data-confirm-close]"));
    await clickOn("[data-confirm=close]");
    await until("the production tab closed", async () =>
      (await tabs()).every((tab) => tab.id !== d),
    );
    await show(b);
    await evaluate(
      `document.querySelector(${json(`${slot(b)} .terminal textarea`)}).focus()`,
    );
  } finally {
    writeClipboard(savedClipboard);
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
    rmSync(prodFile, { force: true });
  }

  // Ending the group: no markers, typing is local again.
  await sessionAction(evaluate, "end-group", slot(b));
  await until(
    "the group ended",
    async () =>
      (await tabs()).every((tab) => tab.member === null) &&
      !(await exists("[data-multi-send-bar]")),
  );
  await type("multisend4\r");
  await until("the local typing", () => ran(b, "multisend4"));
  await show(a);
  await sleep(300);
  if (await ran(a, "multisend4")) fail("typing still reached the old member");
  await show(b);
  step("ending the group removed the markers and made typing local again");

  // The command window (#119): a line is written and corrected first and
  // sent on Enter, to this session, the group or the sessions shown, by the
  // paste path (the card asks where the core says).
  const bar = () => exists("[data-command-window]");
  // The field's text while it has the keys (null when they are elsewhere).
  const field = () =>
    evaluate(
      `document.activeElement?.matches("[data-command-input]") ? document.activeElement.value : null`,
    );
  // The field's text wherever the keys are.
  const fieldText = () =>
    evaluate(`document.querySelector("[data-command-input]")?.value ?? null`);
  // A click in the field, as a user gives it the keys back.
  const intoField = async () => {
    await clickOn("[data-command-input]");
    await until(
      "the keys in the command window",
      async () => (await field()) !== null,
    );
  };
  const targetOption = (target) => `[data-command-target-option=${target}]`;
  // Sends with Enter and says yes to the card if one is asked. Looking at
  // each tab clicks it, which hands the keys to its terminal.
  const sendFromBar = async (word, tabs, what) => {
    await press("Enter", "Enter", 13, 0);
    await until(
      `${what} asked or sent`,
      async () =>
        (await exists("[data-paste-confirm]")) || (await ran(tabs[0], word)),
    );
    if (await exists("[data-paste-confirm]")) {
      await clickOn("[data-paste=send]");
    }
    for (const tab of tabs) {
      await show(tab);
      await until(`${what} in tab ${tab}`, () => ran(tab, word));
    }
  };
  await show(b);
  await press("Y", "KeyY", 89, CTRL | SHIFT);
  await until(
    "the command window open and focused",
    async () => (await field()) === "",
  );
  await screenshot("command-window");
  // Written, not sent: the line is in the field and on no terminal.
  await type("cmdwin1");
  await sleep(300);
  if ((await field()) !== "cmdwin1") fail(`the field holds ${await field()}`);
  if (await ran(b, "cmdwin1")) fail("the command window sent before Enter");
  // This session alone: the other tabs get nothing.
  await sendFromBar("cmdwin1", [b], "the line to this session");
  if ((await fieldText()) !== "") {
    fail(`the field kept a line that was sent: ${await fieldText()}`);
  }
  await show(a);
  await sleep(300);
  if (await ran(a, "cmdwin1")) fail("this session's line reached another tab");
  await show(b);
  // The group: both members get it, asked once if the preferences say so.
  // The group ended above: this builds its own, each tab joined from its
  // own header (a hidden tab's header cannot be clicked).
  await show(a);
  await sessionAction(evaluate, "multi-send", slot(a));
  await show(b);
  await sessionAction(evaluate, "multi-send", slot(b));
  await until(
    "a and b in the group",
    async () => (await tabOf(a)).member && (await tabOf(b)).member,
  );
  // The key, pressed with the keys in a terminal, takes them into the
  // open bar; pressed in the bar, it shuts it.
  await focusTerminal(b);
  await press("Y", "KeyY", 89, CTRL | SHIFT);
  await until(
    "the keys taken into the open command window",
    async () => (await bar()) && (await field()) === "",
  );
  await press("Y", "KeyY", 89, CTRL | SHIFT);
  await until("the command window shut", async () => !(await bar()));
  await press("Y", "KeyY", 89, CTRL | SHIFT);
  await until(
    "the command window open again",
    async () => (await bar()) && (await field()) !== null,
  );
  await clickOn(targetOption("group"));
  if (
    (await evaluate(
      `document.querySelector(${json(targetOption("group"))}).dataset.commandTargetCount`,
    )) !== "2"
  )
    fail("the group target does not count two members");
  await intoField();
  await type("cmdwin2");
  await sendFromBar("cmdwin2", [a, b], "the line to the group");
  // Up recalls what was sent; it is sent again only on Enter.
  await intoField();
  await press("ArrowUp", "ArrowUp", 38, 0);
  if ((await field()) !== "cmdwin2") fail(`Up recalled ${await field()}`);
  // The sessions shown: the visible terminals, group or not.
  await show(b);
  await sessionAction(evaluate, "end-group", slot(b));
  await until(
    "the group ended again",
    async () => !(await exists("[data-multi-send-bar]")),
  );
  const visible = await evaluate(
    `[...document.querySelectorAll(".slot[data-tab]:not([hidden])")].map((each) => Number(each.dataset.tab))`,
  );
  await clickOn(targetOption("shown"));
  if (
    (await evaluate(
      `document.querySelector(${json(targetOption("shown"))}).dataset.commandTargetCount`,
    )) !== String(visible.length)
  )
    fail(`the shown target does not count ${visible.length} sessions`);
  await intoField();
  await evaluate(`document.querySelector("[data-command-input]").select()`);
  await type("cmdwin3");
  await sendFromBar("cmdwin3", visible, "the line to the sessions shown");
  // Escape gives the keys back to the terminal.
  await press("Y", "KeyY", 89, CTRL | SHIFT);
  await until(
    "the command window open for Escape",
    async () => (await field()) !== null,
  );
  await press("Escape", "Escape", 27, 0);
  await until(
    "the command window closed by Escape",
    async () => !(await bar()),
  );
  step(
    "the command window (Ctrl+Shift+Y) held a written line until Enter, sent it to this session alone, the group and the sessions shown through the paste path, recalled it with Up, and Escape closed it",
  );
}
