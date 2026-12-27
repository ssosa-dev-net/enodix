// Areas of the end-to-end smoke test (scripts/smoke.mjs). The first window (its frame, the welcome view, the workspace opened from it)
// and the update check.

import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  NEWER_VERSION,
  PREFERENCES,
  appData,
  checkOpenFolderQuestion,
  checkOwnFrame,
  closePreferences,
  entriesBelow,
  fail,
  filesBelow,
  forgetGoneWorkspace,
  goneWorkspace,
  mouseClick,
  openPreferences,
  otherThingsFolder,
  releaseServer,
  until,
  userData,
  windowCommand,
  workspace,
} from "./helpers.mjs";

/**
 * The test run's banner (#98): the app is started with `--smoke` (only
 * then does it honour ENODIX_CREDENTIAL_STORE, ENODIX_WEB_LINKS_TO and
 * ENODIX_POLICY_FILE), and the window says so for the whole run, in a
 * banner that takes no click.
 */
export async function smokeRunBanner({ evaluate, step }) {
  await until("the test run's banner", () =>
    evaluate(`!!document.querySelector("[data-smoke-banner]")`),
  );
  const banner = await evaluate(`(() => {
    const banner = document.querySelector("[data-smoke-banner]");
    const box = banner.getBoundingClientRect();
    return {
      text: banner.textContent.trim(),
      pointerEvents: getComputedStyle(banner).pointerEvents,
      shown: box.width > 0 && box.height > 0,
    };
  })()`);
  if (
    !/Test run \(--smoke\)/.test(banner.text) ||
    banner.pointerEvents !== "none" ||
    !banner.shown
  )
    fail(`the test run's banner: ${JSON.stringify(banner)}`);
  step("started with --smoke, the window shows the test run's banner");
}

/**
 * The app's own frame (#80): no system title bar; the top bar's buttons
 * minimize (not clicked: a minimized window is hard to bring back from
 * here), maximize and restore; a double click on the bar's empty part
 * maximizes and restores; the bar's empty part is a drag region, its tabs
 * and buttons are not.
 */
export async function windowFrame({ evaluate, mouse, step }) {
  const maximized = () => windowCommand(evaluate, "is_maximized");
  const label = () =>
    evaluate(
      `document.querySelector("[data-window-control=maximize]").getAttribute("aria-label")`,
    );
  await checkOwnFrame(evaluate, "the main window");
  const regions = await evaluate(`(() => {
    const bar = document.querySelector("[data-tab-bar]");
    return {
      bar: bar?.dataset.tauriDragRegion ?? null,
      inside: [...bar.querySelectorAll("[data-tauri-drag-region]")].length,
      side: document.querySelector("[data-side-view] [data-window-bar]")?.dataset.tauriDragRegion ?? null,
    };
  })()`);
  if (regions.bar !== "deep" || regions.inside !== 0 || regions.side !== "deep")
    fail(`the top bar's drag regions are ${JSON.stringify(regions)}`);
  step(
    "no system title bar: the app's top bar (tabs and side view heading) drags the window and holds Minimize, Maximize and Close, named, with tooltips",
  );

  if (await maximized()) fail("the window starts maximized");
  await mouseClick(evaluate, `[data-window-control=maximize]`);
  await until("the window maximized by its button", maximized);
  await until(
    "the button offers Restore",
    async () => (await label()) === "Restore",
  );
  await checkOwnFrame(evaluate, "the maximized window", "Restore");
  await mouseClick(evaluate, `[data-window-control=maximize]`);
  await until(
    "the window restored by its button",
    async () => !(await maximized()),
  );
  await until(
    "the button offers Maximize",
    async () => (await label()) === "Maximize",
  );
  step("Maximize maximized the window and became Restore, which restored it");

  // A double click on the bar's empty part (right of the new-tab button).
  const empty = await evaluate(`(() => {
    const plus = document.querySelector("[data-tab-bar] [data-new-tab]").getBoundingClientRect();
    return { x: Math.round(plus.right + 24), y: Math.round(plus.top + plus.height / 2) };
  })()`);
  const hit = await evaluate(
    `document.elementFromPoint(${empty.x}, ${empty.y})?.closest("[data-tauri-drag-region]")?.matches("[data-tab-bar]") ?? false`,
  );
  if (!hit) fail("the bar's empty part is not where the smoke looked");
  const doubleClickAt = async () => {
    for (const clickCount of [1, 2]) {
      for (const type of ["mousePressed", "mouseReleased"]) {
        await mouse(type, empty, { button: "left", clickCount });
      }
    }
  };
  await doubleClickAt();
  await until("the window maximized by a double click on the bar", maximized);
  await doubleClickAt();
  await until(
    "the window restored by a double click on the bar",
    async () => !(await maximized()),
  );
  step(
    "a double click on the top bar's empty part maximized and restored the window",
  );
}

/**
 * The first window, with no workspace open: the welcome view lists the
 * known workspaces (the gone one marked, and removed from the list), offers
 * open, create and quick connect, and refuses to create over a folder with
 * files; the side views say they need a workspace. It ends by opening the
 * smoke workspace from its row.
 */
export async function welcome({ evaluate, text, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const rows = () =>
    evaluate(`[...document.querySelectorAll("[data-welcome-workspace]")].map(
      (row) => row.dataset.welcomeWorkspace + (row.dataset.unavailable === undefined ? "" : " (gone)"),
    )`);
  await until("the welcome view", () =>
    exists(".slot.connect [data-welcome] [data-welcome-workspaces]"),
  );
  await until("the known workspaces", async () => (await rows()).length === 2);
  if (json(await rows()) !== json([workspace, `${goneWorkspace} (gone)`])) {
    fail(`the welcome view lists ${json(await rows())}`);
  }
  for (const selector of [
    "[data-welcome-form=open] [name=welcome-folder]",
    "[data-welcome-form=create] [name=welcome-folder]",
    "[data-welcome] [data-quick-mode=ssh]",
    "[data-welcome] [data-quick-mode=serial]",
    "[data-welcome] input[name=host]",
  ]) {
    if (!(await exists(selector))) fail(`the welcome view lacks ${selector}`);
  }
  // Side views that need a workspace say so, the Hosts view naming the
  // control above it (#116).
  if (
    !(await text("[data-side-view=hosts] [data-needs-workspace]")).includes(
      "“No workspace” above",
    )
  ) {
    fail("the Hosts view does not say it needs a workspace");
  }
  await mouseClick(evaluate, `[data-rail=snippets]`);
  await until("the Snippets view saying it needs a workspace", () =>
    exists("[data-side-view=snippets] [data-needs-workspace]"),
  );
  await mouseClick(evaluate, `[data-rail=hosts]`);
  await until("the Hosts view back", () => exists("[data-side-view=hosts]"));
  await screenshot("welcome");

  // Creating over a folder with files in it is refused, in the view.
  await evaluate(`(() => {
    const form = document.querySelector("[data-welcome-form=create]");
    const input = form.querySelector("[name=welcome-folder]");
    input.value = ${json(workspace)};
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form.requestSubmit();
  })()`);
  // It says what to do instead, in the view's own words (#116).
  await until("the refusal", async () =>
    (await text("[data-welcome-error]")).includes(
      "not empty; open it as a workspace instead",
    ),
  );
  // A folder that is not there is said plainly, with a way on, not in
  // the system's words (#116).
  await evaluate(`(() => {
    const form = document.querySelector("[data-welcome-form=open]");
    const input = form.querySelector("[name=welcome-folder]");
    input.value = ${json(join(userData, "no-such-folder"))};
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form.requestSubmit();
  })()`);
  await until("the missing folder said", async () =>
    (await text("[data-welcome-error]")).includes(
      "there is no such folder; check the path",
    ),
  );
  if ((await text("[data-welcome-error]")).includes("os error")) {
    fail(`the welcome view says: ${await text("[data-welcome-error]")}`);
  }
  // A folder of other things, chosen by mistake, is asked about first,
  // with Cancel focused; nothing is written before the answer nor after
  // Cancel (#131).
  const documents = otherThingsFolder();
  const documentsBefore = entriesBelow(documents);
  await evaluate(`(() => {
    const form = document.querySelector("[data-welcome-form=open]");
    const input = form.querySelector("[name=welcome-folder]");
    input.value = ${json(documents)};
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form.requestSubmit();
  })()`);
  await until("the question about a folder of other things", () =>
    exists("[data-confirm-open-folder] [data-confirm-folder=cancel]"),
  );
  await checkOpenFolderQuestion(evaluate, text, documents);
  if (json(entriesBelow(documents)) !== json(documentsBefore))
    fail("the folder was written into before the answer");
  await screenshot("welcome-other-folder");
  await mouseClick(evaluate, "[data-confirm-folder=cancel]");
  await until(
    "the question gone",
    async () => !(await exists("[data-confirm-open-folder]")),
  );
  if (!(await exists("[data-welcome]"))) fail("Cancel left the welcome view");
  if (await exists("[data-welcome-error]"))
    fail(`Cancel says: ${await text("[data-welcome-error]")}`);
  // The shell's own answers come after the question; give a late write a
  // moment to show.
  await sleep(500);
  if (json(entriesBelow(documents)) !== json(documentsBefore))
    fail("the folder was written into after Cancel");
  step(
    "a folder of other things is asked about first (Cancel focused) and nothing is written before the answer nor after Cancel",
  );
  await evaluate(`(() => {
    const input = document.querySelector("[data-welcome-form=open] [name=welcome-folder]");
    input.value = "";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);

  // The gone folder is taken off the list.
  await forgetGoneWorkspace(evaluate);
  await until(
    "the gone workspace off the list",
    async () => json(await rows()) === json([workspace]),
  );
  step(
    "the welcome view lists the known workspaces (a gone one marked and removed), offers open, create and quick connect; side views ask for a workspace",
  );

  await mouseClick(evaluate, `[data-welcome-workspace=${json(workspace)}]`);
  await until(
    "the welcome view gone",
    async () => !(await exists("[data-welcome]")),
  );
}

/**
 * The first window of a new data folder: the bundled typeface, the test run's
 * banner, the window's own frame, the welcome view, the workspace opened from
 * it with its malformed file reported, and the empty pane.
 */
export async function firstWindow({
  workspaceBefore,
  evaluate,
  text,
  mouse,
  devtools,
  screenshot,
  step,
}) {
  // The interface typeface and icons ship inside the app: the font is
  // loaded, and nothing was requested from anywhere but the app itself.
  const fontLoaded = () =>
    evaluate(
      `[...document.fonts].some((f) => f.family.includes("Atkinson") && f.status === "loaded")`,
    );
  await until("the bundled interface typeface", fontLoaded);
  const assets = await evaluate(`(() => {
    return {
      font: [...document.fonts].some((f) => f.family.includes("Atkinson") && f.status === "loaded"),
      icons: document.querySelectorAll("svg.lucide-icon").length,
      outside: performance.getEntriesByType("resource")
        .map((r) => r.name)
        .filter((n) => new URL(n).origin !== location.origin && !/^(ipc|asset):/.test(n) && !/\\/\\/ipc\\.localhost\\//.test(n)),
    };
  })()`);
  if (!assets.font || assets.icons === 0 || assets.outside.length > 0) {
    fail(
      `the bundled font and icons are not what is shown: ${JSON.stringify(assets)}`,
    );
  }
  step("the interface typeface and icons are bundled: no request left the app");

  // Started with --smoke, the window says it is a test run (#98).
  await smokeRunBanner({ evaluate, step });

  // The app draws its own frame (#80).
  await windowFrame({ evaluate, mouse, step });

  // With no workspace to reopen, the first window is the welcome view: the
  // known workspaces (a gone folder marked), open, create and quick
  // connect; the side views say they need a workspace.
  await welcome({ evaluate, text, screenshot, step });

  // The workspace opened from the welcome view: its tree is shown, and the
  // malformed file is reported by name without stopping the rest from
  // loading.
  await until("the opened workspace's tree", () =>
    evaluate(
      `[...document.querySelectorAll("nav button")].some((b) => b.textContent.includes("Lab"))`,
    ),
  );
  // One line at the foot of the Hosts view, which opens the list.
  await until("the malformed file reported", async () =>
    (await text("[data-problems]")).includes("in the workspace's files"),
  );
  {
    // Only the identity file is added (as by every release since #25).
    const after = filesBelow(workspace);
    const changed = Object.keys({ ...workspaceBefore, ...after }).filter(
      (path) =>
        path !== "_workspace.yaml" && workspaceBefore[path] !== after[path],
    );
    if (changed.length > 0) {
      fail(`opening the workspace changed ${JSON.stringify(changed)}`);
    }
    if (
      workspaceBefore["_workspace.yaml"] !== undefined &&
      workspaceBefore["_workspace.yaml"] !== after["_workspace.yaml"]
    ) {
      fail("opening the workspace rewrote its identity file");
    }
  }
  step("opening the workspace changed none of its files");
  await until("the malformed file reported, still", async () =>
    (await text("[data-problems]")).includes("in the workspace's files"),
  );
  await mouseClick(evaluate, `[data-problems]`);
  await until("the malformed file listed", async () =>
    (await text("[data-problems-list]")).includes("broken.yaml"),
  );
  await mouseClick(evaluate, `[data-problems]`);
  // Folded away, the Hosts icon still says so.
  if (
    await evaluate(
      `!!document.querySelector("[data-rail=hosts][data-problems]")`,
    )
  ) {
    fail("the Hosts icon is marked while the Hosts view shows the problems");
  }
  await mouseClick(evaluate, `[data-rail=hosts]`);
  await until("the Hosts icon marked while folded", () =>
    evaluate(`!!document.querySelector("[data-rail=hosts][data-problems]")`),
  );
  await screenshot("problems-folded");
  await mouseClick(evaluate, `[data-rail=hosts]`);
  await until("the Hosts view back", () =>
    evaluate(`!!document.querySelector("[data-side-view=hosts]")`),
  );
  step(
    "the workspace opened, with the malformed file reported at the foot (and on the folded Hosts icon)",
  );

  // With a workspace open, the empty pane offers the palette as well as
  // quick connect (SSH and serial).
  await until("the connect view", () =>
    evaluate(
      `!!document.querySelector(".slot.connect [data-connect-view] [data-empty-pane=palette]")`,
    ),
  );
  if (
    !(await evaluate(
      `!!document.querySelector(".slot.connect [data-quick-mode=ssh]") && !!document.querySelector(".slot.connect [data-quick-mode=serial]")`,
    ))
  ) {
    fail("the empty pane does not offer SSH and serial quick connect");
  }
  if (await evaluate(`!!document.querySelector("[data-welcome]")`)) {
    fail("the welcome view stayed with a workspace open");
  }
  // It says how a host of the tree is connected (#116).
  if (
    !(await text(".slot.connect [data-connect-hint]")).startsWith(
      "Double-click a host in the Hosts view to connect",
    )
  ) {
    fail("the connect view does not say a double-click connects");
  }
  await mouseClick(evaluate, `.slot.connect [data-empty-pane=palette]`);
  await until("the palette from the empty pane", () =>
    evaluate(`!!document.querySelector("input[name=palette-query]")`),
  );
  await until("the palette's field focused", () =>
    evaluate(`document.activeElement?.name === "palette-query"`),
  );
  await devtools.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    key: "Escape",
    code: "Escape",
    windowsVirtualKeyCode: 27,
  });
  await until(
    "the palette closed",
    async () =>
      !(await evaluate(
        `!!document.querySelector("input[name=palette-query]")`,
      )),
  );
  await screenshot("empty-pane");
  step("the empty pane offers the palette and quick connect (SSH, serial)");
}

/**
 * The update check at start: the installed build (an uninstaller beside it) finds
 * the newer release and offers it, installs nothing until asked (and this
 * build, not made by the release script, refuses to), and the check is then
 * turned off in the preferences.
 */
export async function updateCheck({ evaluate, text, screenshot, step }) {
  const notice = await until("the update notice", () =>
    evaluate(`(() => {
      const notice = document.querySelector("[data-update]");
      return notice && {
        action: notice.dataset.update,
        version: notice.dataset.updateVersion,
        install: !!notice.querySelector("[data-update-install]"),
      };
    })()`),
  );
  if (
    notice.action !== "install" ||
    notice.version !== NEWER_VERSION ||
    !notice.install
  ) {
    fail(`the update notice: ${JSON.stringify(notice)}`);
  }
  if (releaseServer.requests !== 1) {
    fail(`the release server was asked ${releaseServer.requests} times`);
  }
  await screenshot("update-offered");
  step(`at start, the installed build offered version ${NEWER_VERSION}`);

  await mouseClick(evaluate, `[data-update-install]`);
  const refused = await until("the install refused", () =>
    text("[data-update-error]"),
  );
  if (!/cannot install updates/.test(refused)) {
    fail(`installing in a development build: ${refused}`);
  }
  step("installing waits for a click, and a non-release build refuses it");

  await mouseClick(evaluate, `[data-update-later]`);
  await until("the notice closed", () =>
    evaluate(`!document.querySelector("[data-update]")`),
  );

  await openPreferences(evaluate);
  const before = await until("the update preference", () =>
    evaluate(`(() => {
      const box = document.querySelector("[name=preference-check-for-updates]");
      const status = document.querySelector("[data-update-status]");
      return box && { checked: box.checked, status: status.dataset.updateStatus };
    })()`),
  );
  if (!before.checked || before.status !== "available") {
    fail(`the update preference at first: ${JSON.stringify(before)}`);
  }
  await mouseClick(evaluate, `[name=preference-check-for-updates]`);
  await until("the update check saved as off", () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8").includes(
      "check_for_updates: false",
    ),
  );
  await closePreferences(evaluate);
  step("the update check was turned off in the preferences");

  // The config git store's folder (#163): a row with a field and a Browse
  // button; what is typed stays after Preferences is closed and reopened.
  const gitField = `${PREFERENCES} [name=preference-config-git-repository]`;
  const setGitFolder = (folder) =>
    evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(gitField)});
      field.value = ${JSON.stringify(folder)};
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const gitFolder = join(userData, "config-git-store");
  await openPreferences(evaluate);
  await until("the config git store row", () =>
    evaluate(`!!document.querySelector("#preference-config-git-repository")
      && !!document.querySelector("[data-config-git-browse]")`),
  );
  await setGitFolder(gitFolder);
  // Kept for the open workspace (#531).
  await until("the git folder saved", () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8").includes(
      "config_git_repositories:",
    ),
  );
  await closePreferences(evaluate);
  await openPreferences(evaluate);
  await until(
    "the git folder kept",
    async () =>
      (await evaluate(
        `document.querySelector(${JSON.stringify(gitField)})?.value`,
      )) === gitFolder,
  );
  // Masking secrets (#163): on for the git store as it starts, off for
  // copies; ticking the second is saved.
  await until(
    "the mask boxes at their defaults",
    async () =>
      (await evaluate(`(() => {
        const git = document.querySelector("[name=preference-config-git-mask]");
        const out = document.querySelector("[name=preference-config-export-mask]");
        return !!git && !!out && git.checked && !out.checked;
      })()`)) === true,
  );
  await evaluate(
    `document.querySelector("[name=preference-config-export-mask]").click()`,
  );
  await until("the export mask saved", () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8").includes(
      "config_export_mask_secrets: true",
    ),
  );
  await evaluate(
    `document.querySelector("[name=preference-config-export-mask]").click()`,
  );
  await until("the export mask cleared again", () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8").includes(
      "config_export_mask_secrets: false",
    ),
  );
  // A folder inside another repository: what follows is said, and commits
  // there are allowed only by the user, who can take that back.
  const outerRepository = join(userData, "outer-repository");
  const innerFolder = join(outerRepository, "configs");
  mkdirSync(innerFolder, { recursive: true });
  execFileSync("git", ["init", "-q", outerRepository]);
  const outerNote = (state) =>
    evaluate(
      `!!document.querySelector('${PREFERENCES} [data-outer-repository=${state}]')`,
    );
  const click = (selector) =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${PREFERENCES} ${selector}`)}).click()`,
    );
  await setGitFolder(innerFolder);
  await until("the question about the other repository", () =>
    outerNote("asking"),
  );
  await click("[data-outer-repository-allow]");
  await until("the other repository allowed", () => outerNote("approved"));
  const gitApproval = "[data-approval=gitFolder] [data-approval-take-back]";
  await until("the approval in the list", () =>
    evaluate(
      `!!document.querySelector(${JSON.stringify(`${PREFERENCES} ${gitApproval}`)})`,
    ),
  );
  await click(gitApproval);
  await until("the question again", () => outerNote("asking"));
  step("a config git store inside another repository was asked about");
  await setGitFolder("");
  await until("the git folder cleared", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(gitField)})?.value === ""`,
    ),
  );
  await closePreferences(evaluate);
  step("the config git store folder was set in the preferences and kept");
}
