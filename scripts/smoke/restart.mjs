// Areas of the end-to-end smoke test (scripts/smoke.mjs). The app started again, as a portable copy.

import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import {
  INSTALLED_MARKER,
  PORTABLE_MARKER,
  RELEASE_PAGE,
  SIDE_PANEL_WIDTH,
  SIDE_VIEW_KEPT,
  browserEnded,
  chooseEntry,
  connectDevTools,
  evaluateIn,
  fail,
  mouseClick,
  openPreferences,
  openedLinks,
  releaseServer,
  showSideView,
  startApp,
  until,
} from "./helpers.mjs";
import { jobCutByClosing } from "./jobs.mjs";
import { pythonAfterRestart } from "./python.mjs";

/**
 * The app started again after `quittingWithLiveSessions`, now as a portable
 * copy: what earlier areas chose is still there (the preferences, the side
 * view, the known workspaces, the Python), and the job it was closed on is
 * kept as cancelled. `app` has ended already. Resolves to the new copy and its
 * page.
 */
export async function restart({
  app,
  devtools,
  cutByClosing,
  pythonInterpreter,
  step,
}) {
  devtools.close();

  // The restarted app is a portable copy, with the update check off.
  const requestsBeforeRestart = releaseServer.requests;
  rmSync(INSTALLED_MARKER, { force: true });
  writeFileSync(PORTABLE_MARKER, "smoke test\n");

  // Preferences survive a restart: the app comes back light, with the
  // font size and scrollback chosen.
  app.kill();
  await new Promise((resolve) =>
    app.exitCode === null ? app.once("exit", resolve) : resolve(),
  );
  await browserEnded();
  const restartedApp = startApp();
  const restarted = await connectDevTools();
  const evaluateAgain = evaluateIn(restarted);
  await until("the light theme after a restart", () =>
    // The attribute is there before the page is drawn; the button is not.
    evaluateAgain(
      `document.documentElement.dataset.theme === "light" && !!document.querySelector("[data-open-preferences]")`,
    ),
  );
  await openPreferences(evaluateAgain);
  const expected = {
    theme: "light",
    family: "Consolas",
    size: "15",
    scrollback: "2000",
    copyOnSelect: true,
    rightClickPaste: true,
    confirmMultiLinePaste: false,
  };
  const kept = await until("the Preferences tab after a restart", async () => {
    const shown = await evaluateAgain(`(() => {
      const dialog = document.querySelector("[data-view=preferences]");
      const field = (name) => dialog?.querySelector("[name=" + name + "]");
      return dialog && {
        theme: field("preference-theme").value,
        family: field("preference-font-family").value,
        size: field("preference-font-size").value,
        scrollback: field("preference-scrollback").value,
        copyOnSelect: field("preference-copy-on-select").checked,
        rightClickPaste: field("preference-right-click-paste").checked,
        confirmMultiLinePaste: field("preference-confirm-multi-line-paste").checked,
      };
    })()`);
    // The dialog shows the defaults until the core's answer arrives.
    return JSON.stringify(shown) === JSON.stringify(expected) ? shown : null;
  });
  if (JSON.stringify(kept) !== JSON.stringify(expected)) {
    fail(`preferences after a restart: ${JSON.stringify(kept)}`);
  }
  step("the preferences were kept across a restart");
  const panels = await until("the side view after a restart", () =>
    evaluateAgain(`(() => {
      const left = document.querySelector("[data-side-view]");
      return left && {
        view: left.dataset.sideView,
        rail: document.querySelector("[data-rail][data-active]")?.dataset.rail,
        left: Math.round(left.getBoundingClientRect().width),
      };
    })()`),
  );
  if (
    panels.left !== SIDE_PANEL_WIDTH ||
    panels.view !== SIDE_VIEW_KEPT ||
    panels.rail !== SIDE_VIEW_KEPT
  ) {
    fail(`the side view after a restart: ${JSON.stringify(panels)}`);
  }
  step("the side view and its width were kept across a restart");
  await showSideView(evaluateAgain, "hosts");

  // The known workspaces survive it too, and the last one opened reopens.
  await until(
    "the smoke workspace reopened",
    async () =>
      (await evaluateAgain(
        `document.querySelector("[data-workspace-menu]")?.textContent.trim()`,
      )) === "smoke-workspace",
  );
  await chooseEntry(evaluateAgain, "[data-workspace-menu]", "workspaces");
  const listed = await until("the switcher after a restart", () =>
    evaluateAgain(`(() => {
      const rows = [...document.querySelectorAll("[data-workspace]")];
      return rows.length > 0 && rows.map((row) => row.querySelector(".name").textContent);
    })()`),
  );
  if (
    JSON.stringify(listed) !== JSON.stringify(["smoke-workspace", "customer-b"])
  ) {
    fail(`the switcher lists after a restart: ${JSON.stringify(listed)}`);
  }
  step("the known workspaces were kept across a restart");
  // Closed by Escape, as a user would before going on.
  for (const type of ["keyDown", "keyUp"]) {
    await restarted.send("Input.dispatchKeyEvent", {
      type,
      key: "Escape",
      code: "Escape",
      windowsVirtualKeyCode: 27,
    });
  }
  await until(
    "the switcher closed",
    async () =>
      !(await evaluateAgain(
        `!!document.querySelector("[data-dialog=workspaces]")`,
      )),
  );

  await jobCutByClosing({ evaluate: evaluateAgain, run: cutByClosing, step });

  await pythonAfterRestart({
    evaluate: evaluateAgain,
    expected: pythonInterpreter,
    step,
  });

  await portableUpdateCheck({
    evaluate: evaluateAgain,
    requestsBeforeRestart,
    step,
  });
  return { app: restartedApp, devtools: restarted };
}

/**
 * After the restart, as a portable copy with the check off: no request at
 * start; "Check now" asks once and only announces the release, with its
 * download page (recorded, never opened in a browser) and no install.
 */
export async function portableUpdateCheck({
  evaluate,
  requestsBeforeRestart,
  step,
}) {
  if (!(await evaluate(`!!document.querySelector("[data-view=preferences]")`)))
    await mouseClick(evaluate, "[data-open-preferences]");
  const status = await until("the update status after a restart", () =>
    evaluate(`(() => {
      const status = document.querySelector("[data-update-status]");
      return status?.dataset.updateStatus && {
        kind: status.dataset.updateStatus,
        text: status.textContent,
      };
    })()`),
  );
  if (status.kind !== "disabled" || !/portable/.test(status.text)) {
    fail(`the update status after a restart: ${JSON.stringify(status)}`);
  }
  // Give a stray request time to arrive.
  await sleep(1500);
  if (releaseServer.requests !== requestsBeforeRestart) {
    fail("the app asked the release server on its own with the check off");
  }
  step("with the check off, the app made no request at start");

  await mouseClick(evaluate, `[data-update-check-now]`);
  const notice = await until("the portable copy's notice", () =>
    evaluate(`(() => {
      const notice = document.querySelector("[data-update]");
      return notice && {
        action: notice.dataset.update,
        install: !!notice.querySelector("[data-update-install]"),
        page: !!notice.querySelector("[data-update-page]"),
      };
    })()`),
  );
  if (notice.action !== "notify" || notice.install || !notice.page) {
    fail(`the portable copy's notice: ${JSON.stringify(notice)}`);
  }
  if (releaseServer.requests !== requestsBeforeRestart + 1) {
    fail(
      `"Check now" asked ${releaseServer.requests - requestsBeforeRestart} times`,
    );
  }
  await mouseClick(evaluate, `[data-update-page]`);
  await until(
    "the download page opened",
    () =>
      existsSync(openedLinks) &&
      readFileSync(openedLinks, "utf8").includes(RELEASE_PAGE),
  );
  step("the portable copy only announced the release, with its download page");
}
