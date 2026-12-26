// Areas of the end-to-end smoke test (scripts/smoke.mjs). Files on a device: the Files tab, transfers, file jobs.

import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CREDENTIALS,
  CTRL,
  JOB_TAB,
  ONE_TIME_CODE,
  OTP_USERNAME,
  PASSWORD,
  RUN_TAB,
  SCP_PORT,
  SHOWN_SESSION,
  SSH_PORT,
  TELNET_PORT,
  TIMEOUT_MS,
  USERNAME,
  appData,
  closeTabOf,
  closeWithButton,
  expandFolder,
  fail,
  hostAction,
  hostActionOffered,
  menuEntries,
  mouseClick,
  moveToNewWindow,
  newProfile,
  openRun,
  paneTool,
  reachable,
  readClipboard,
  scpFolder,
  screenOf,
  sendWaitingLogins,
  sessionAction,
  sftpFolder,
  showDetails,
  showSideView,
  still,
  tabsIn,
  until,
  userData,
  windowOpen,
  workspace,
} from "./helpers.mjs";

/**
 * The Files tab (#103) against the test SSH server's SFTP folder: a typed
 * login and an unknown host key asked over the tab (mouse and keyboard,
 * Cancel saying why), a stored profile listing the platform's file folder
 * without a question, one tab per host from the details sheet, the tree's
 * context menu, a session's menu and its tab's menu, and from a session
 * window; not offered for telnet, serial or quick connections; the path
 * box, a folder clicked, Up and Refresh; rename, delete, new folder and a
 * rename onto an existing name; production's colour, mark and questions
 * (Cancel focused); a cut connection with its reason and Reconnect; closing
 * the tab closing its connection (the server counts them), the terminal to
 * the same host unaffected.
 */
export async function filesTab({
  evaluate,
  devtools,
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
  const press = async (key, code, windowsVirtualKeyCode) => {
    const event = { key, code, windowsVirtualKeyCode };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "rawKeyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  const folder = join(workspace, "Files");
  const platformsFile = join(workspace, "_platforms.yaml");
  const typedFile = join(workspace, "files-typed.yaml");
  const knownHosts = join(appData, "known_hosts");
  const savedKnownHosts = existsSync(knownHosts)
    ? readFileSync(knownHosts, "utf8")
    : null;
  const savedPlatforms = existsSync(platformsFile)
    ? readFileSync(platformsFile, "utf8")
    : null;
  const r1 = "Files/files-r1.yaml";
  const prod = "Files/files-prod.yaml";
  const typed = "files-typed.yaml";
  const tabOf = (host) => `.slot.view [data-view=files][data-host="${host}"]`;
  const row = (host) => `nav [data-host="${host}"]`;
  const local = (path) => join(sftpFolder, path);
  const filesState = (host) =>
    evaluate(
      `document.querySelector(${json(tabOf(host))})?.dataset.filesState ?? null`,
    );
  const shownFolder = (host) =>
    evaluate(
      `document.querySelector(${json(`${tabOf(host)} [data-files-folder]`)})?.dataset.filesFolder ?? null`,
    );
  const names = (host) =>
    evaluate(
      `[...document.querySelectorAll(${json(`${tabOf(host)} [data-files-entry]`)})].map((r) => r.dataset.filesEntry)`,
    );
  const reason = (host) =>
    evaluate(
      `document.querySelector(${json(`${tabOf(host)} [data-files-reason]`)})?.textContent ?? ""`,
    );
  const filesTabs = (host) =>
    evaluate(`document.querySelectorAll(${json(tabOf(host))}).length`);
  const listed = async (host, where) => {
    try {
      await until(
        `${host}'s files listed in ${where}`,
        async () =>
          (await filesState(host)) === "connected" &&
          (await shownFolder(host)) === where,
      );
    } catch (error) {
      const seen = await evaluate(`(() => {
        const tab = document.querySelector(${json(tabOf(host))});
        return tab && {
          state: tab.dataset.filesState,
          folder: tab.querySelector("[data-files-folder]")?.dataset.filesFolder,
          text: tab.textContent.slice(0, 300),
          focused: document.activeElement?.outerHTML.slice(0, 120),
        };
      })()`);
      fail(`${error.message}; the tab shows ${json(seen)}`);
    }
  };
  const contextMenu = async (host) => {
    await mouseClick(evaluate, row(host), { button: "right" });
    await until(`${host}'s context menu`, () =>
      exists("[role=menu] [data-menu=details]"),
    );
  };
  const closeMenu = async () => {
    await press("Escape", "Escape", 27);
    await until(
      "the menu closed",
      async () =>
        !(await exists("[role=menu]")) &&
        !(await exists("[data-session-actions]")),
    );
  };
  // Types the login over the tab with the keyboard: the username field
  // has the focus, Tab goes to the password, Enter sends. Asked again, the
  // form has the username, and the focus is on the password.
  const typeLogin = async (host, { again = false } = {}) => {
    const form = `${tabOf(host)} [data-login-prompt]`;
    if (!again) {
      await until("the login asked over the tab", async () =>
        evaluate(
          `document.activeElement === document.querySelector(${json(`${form} input[name=answer-0]`)})`,
        ),
      );
      await type(USERNAME);
      await press("Tab", "Tab", 9);
    }
    await until("the password field focused", () =>
      evaluate(
        `document.activeElement === document.querySelector(${json(`${form} input[name=answer-1]`)})`,
      ),
    );
    await type(`${PASSWORD}\r`);
  };
  const closeFilesTab = (host) => closeTabOf(evaluate, tabOf(host));

  rmSync(sftpFolder, { recursive: true, force: true });
  mkdirSync(local("flash"), { recursive: true });
  mkdirSync(local("logs"), { recursive: true });
  mkdirSync(local("Zeta"), { recursive: true });
  mkdirSync(local("empty"), { recursive: true });
  writeFileSync(local("flash/boot.bin"), "boot");
  writeFileSync(local("logs/old.log"), "old");
  writeFileSync(local("notes.txt"), "hostname r1\n");
  writeFileSync(local(".hidden"), "x");
  writeFileSync(local("b.cfg"), "b");

  try {
    await newProfile(evaluate);
    await fillForm(
      {
        "profile-name": "files-login",
        "profile-username": USERNAME,
        "profile-password": PASSWORD,
      },
      `${CREDENTIALS} form`,
    );
    await until("the files profile listed", () =>
      exists(`${CREDENTIALS}[data-mode=list] [data-profile="files-login"]`),
    );
    await showSideView(evaluate, "hosts");
    // The platform puts files in /flash; a typed login at the top.
    writeFileSync(
      platformsFile,
      `${savedPlatforms ?? ""}smoke-files:\n  prompt: 'test-ssh\\$ '\n  file_folder: /flash\n`,
    );
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "_folder.yaml"),
      `credential_profile: files-login\nport: ${SSH_PORT}\n`,
    );
    writeFileSync(
      join(folder, "files-r1.yaml"),
      "address: 127.0.0.1\nplatform: smoke-files\n",
    );
    writeFileSync(
      join(folder, "files-prod.yaml"),
      "address: 127.0.0.1\nenvironment: production\n",
    );
    writeFileSync(
      join(folder, "files-telnet.yaml"),
      `address: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\n`,
    );
    writeFileSync(
      join(folder, "files-serial.yaml"),
      "address: 192.0.2.51\nprotocol: serial\nserial:\n  port: COM250\n",
    );
    writeFileSync(typedFile, `address: 127.0.0.1\nport: ${SSH_PORT}\n`);
    const folderRow = 'nav button[data-item=folder][data-path="Files"]';
    await until("the Files folder in the tree", () => exists(folderRow));
    await expandFolder(evaluate, folderRow);
    await until(
      "the files hosts in the tree",
      async () => (await exists(row(r1))) && (await exists(row(typed))),
    );
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the files hosts");

    // A typed login and an unknown host key, over the tab. The key is
    // unknown: the trusted keys start empty (and are put back after).
    writeFileSync(knownHosts, "");
    await contextMenu(typed);
    await until("Files in the context menu", () =>
      exists("[role=menu] [data-menu=files]"),
    );
    await clickOn("[role=menu] [data-menu=files]");
    await until("the login asked over the Files tab", () =>
      exists(`${tabOf(typed)} [data-files-login] [data-login-prompt]`),
    );
    await clickOn(
      `${tabOf(typed)} [data-login-prompt] .actions button[type=button]`,
    );
    await until(
      "the cancelled login said",
      async () =>
        (await filesState(typed)) === "failed" &&
        (await reason(typed)).includes("no login was given"),
    );
    await clickOn(`${tabOf(typed)} [data-files-action=reconnect]`);
    await typeLogin(typed);
    await until("the unknown key asked over the tab", () =>
      exists(
        `${tabOf(typed)} [data-host-key=first-use] [data-decision=cancel]:not(:disabled)`,
      ),
    );
    await clickOn(`${tabOf(typed)} [data-decision=cancel]`);
    await until(
      "the refused key said",
      async () =>
        (await filesState(typed)) === "failed" &&
        (await reason(typed)).includes("host key"),
    );
    await screenshot("files-not-connected");
    await clickOn(`${tabOf(typed)} [data-files-action=reconnect]`);
    await typeLogin(typed, { again: true });
    // Trust and remember has the focus: Enter takes it.
    await until("the key asked again, focused", () =>
      evaluate(
        `document.activeElement === document.querySelector(${json(`${tabOf(typed)} [data-decision=trustAndRemember]`)})`,
      ),
    );
    // A key with its character, as typing sends it: a button acts on that.
    await type(String.fromCharCode(13));
    await listed(typed, "/");
    const expected = [
      "empty",
      "flash",
      "logs",
      "Zeta",
      ".hidden",
      "b.cfg",
      "notes.txt",
    ];
    if (json(await names(typed)) !== json(expected))
      fail(`the listing is ${json(await names(typed))}`);
    const cells = await evaluate(
      `[...document.querySelectorAll(${json(`${tabOf(typed)} [data-files-entry="notes.txt"] td`)})].map((cell) => cell.textContent.trim())`,
    );
    // The first cell holds the file's Download tick box (#106).
    if (cells[2] !== "12 B" || !cells[3] || !/^[rwx-]{9}$/.test(cells[4] ?? ""))
      fail(`notes.txt shows ${json(cells)}`);
    if (
      (await evaluate(
        `document.querySelector("[data-tab-bar] [data-tab-view=files] [data-tab-name]")?.textContent`,
      )) !== "Files files-typed"
    )
      fail("the Files tab is not named after its host");
    await screenshot("files");
    step(
      "a typed login and an unknown host key are asked over the Files tab (mouse and keyboard; Cancel says why); folders first, hidden files, size, time and permissions",
    );
    await closeFilesTab(typed);

    // A stored profile: no question; the platform's file folder.
    await clickOn(row(r1));
    await showDetails(evaluate);
    await until("Files in the details", () => exists(".side [data-menu-open]"));
    await hostAction(evaluate, "data-open-files");
    await listed(r1, "/flash");
    if (process.env.TRIAL_DRAG) {
      const { execFileSync } = await import("node:child_process");
      const ps = (...args) => {
        const said = execFileSync(
          "powershell",
          [
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            "scripts/smoke/trial-drag.ps1",
            ...args,
          ],
          { encoding: "utf8" },
        );
        console.log(said);
        return said;
      };
      await evaluate(
        `void (window.seen = [], ['mousedown','mousemove','mouseup','pointerdown','dragstart'].forEach((t) => window.addEventListener(t, (e) => { if (t !== 'mousemove' || !String(window.seen.at(-1)).startsWith('mousemove')) window.seen.push(t + ' ' + e.buttons + ' ' + e.clientX + ',' + e.clientY + ' ' + (e.target.tagName ?? '')); window.last = [e.clientX, e.clientY]; }, true)))`,
      );
      const [, px, py] = /probe (\d+) (\d+)/.exec(ps("-Into", "probe"));
      const last = JSON.parse(
        await evaluate("JSON.stringify([...window.last, devicePixelRatio])"),
      );
      console.log("page saw", last);
      const pull = async (entry, into, ...more) => {
        mkdirSync(into, { recursive: true });
        const at = JSON.parse(
          await evaluate(`(() => {
          const it = document.querySelector(${json(tabOf(r1))} + ' [data-files-entry="${entry}"] td.name').firstElementChild;
          it.scrollIntoView({ block: "center" });
          const r = it.getBoundingClientRect();
          return JSON.stringify([r.x + Math.min(r.width / 2, 30), r.y + r.height / 2]);
        })()`),
        );
        const x = Number(px) + (at[0] - last[0]) * last[2];
        const y = Number(py) + (at[1] - last[1]) * last[2];
        ps(
          "-Into",
          into,
          "-X",
          String(x),
          "-Y",
          String(y),
          "-Picture",
          join(process.env.SMOKE_SCREENSHOTS, "drag-" + entry + more.join("")),
          ...more,
        );
        console.log(
          await evaluate(
            `[...document.querySelectorAll('[data-transfer], [data-files-error], [role=dialog]')].map((e) => e.innerText).join(' | ')`,
          ),
        );
        console.log(await evaluate("JSON.stringify(window.seen.splice(0))"));
      };
      const into = "C:\\dragged";
      await pull("boot.bin", into);
      await clickOn(`${tabOf(r1)} [data-files-action=up]`);
      await listed(r1, "/");
      await pull("flash", into);
      await pull("b.cfg", into);
      await pull("logs", into, "-Esc");
      await pull("empty", into);
      process.exit(0);
    }
    if (json(await names(r1)) !== json(["boot.bin"]))
      fail(`/flash lists ${json(await names(r1))}`);
    if (
      await exists(
        `${tabOf(r1)} [data-host-key], ${tabOf(r1)} [data-login-prompt]`,
      )
    )
      fail("a stored profile asked a question");
    await contextMenu(r1);
    await until("Files in the context menu", () =>
      exists("[role=menu] [data-menu=files]"),
    );
    await clickOn("[role=menu] [data-menu=files]");
    await until("the same tab shown", () =>
      exists(
        `.slot.view[data-view-active] [data-view=files][data-host="${r1}"]`,
      ),
    );
    if ((await filesTabs(r1)) !== 1)
      fail(`files-r1 has ${await filesTabs(r1)} Files tabs`);
    step(
      "with a stored profile the Files tab lists the platform's file folder without a question; the details and the context menu show one tab per host",
    );

    // A name pulled with the button of the page only: the desktop's own button
    // is up, so the shell sees a drag let go at once (#167). A real drag onto
    // Explorer is tried by hand.
    await until("names that can be dragged out", () =>
      exists(`${tabOf(r1)}[data-files-drag-out]`),
    );
    const name = await evaluate(`(() => {
      const r = document.querySelector(${json(`${tabOf(r1)} [data-files-entry="boot.bin"] .plain`)}).getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
    })()`);
    const pointer = (type, x, y, buttons) =>
      devtools.send("Input.dispatchMouseEvent", {
        type,
        x,
        y,
        buttons,
        button: type === "mouseMoved" && !buttons ? "none" : "left",
        clickCount: type === "mouseMoved" ? 0 : 1,
      });
    await evaluate(
      `void (window.smokePulled = false, new MutationObserver(() => (window.smokePulled = true)).observe(document.querySelector(${json(tabOf(r1))}), { attributeFilter: ["data-files-pulling"] }))`,
    );
    await pointer("mouseMoved", name.x, name.y, 0);
    await pointer("mousePressed", name.x, name.y, 1);
    for (const far of [4, 12, 24])
      await pointer("mouseMoved", name.x + far, name.y + far, 1);
    await pointer("mouseReleased", name.x + 24, name.y + 24, 0);
    await until("a drag begun and ended", async () =>
      evaluate(
        `window.smokePulled && !document.querySelector(${json(tabOf(r1))}).dataset.filesPulling`,
      ),
    );
    if (
      await exists(
        `${tabOf(r1)} [data-transfer], ${tabOf(r1)} [data-files-error]`,
      )
    )
      fail("a drag let go at once started a transfer or failed");
    step("a name can be dragged out; let go at once, it fetches nothing");

    // The path box, a folder clicked, Up and Refresh; a missing path.
    const bar = `${tabOf(r1)} form`;
    await fillForm({ "files-path": "/logs" }, bar);
    await listed(r1, "/logs");
    if (json(await names(r1)) !== json(["old.log"]))
      fail(`/logs lists ${json(await names(r1))}`);
    await clickOn(`${tabOf(r1)} [data-files-action=up]`);
    await listed(r1, "/");
    await clickOn(`${tabOf(r1)} [data-files-open="logs"]`);
    await listed(r1, "/logs");
    await clickOn(`${tabOf(r1)} [data-files-action=up]`);
    await listed(r1, "/");
    writeFileSync(local("fresh.txt"), "fresh");
    await clickOn(`${tabOf(r1)} [data-files-action=refresh]`);
    await until("fresh.txt after Refresh", async () =>
      (await names(r1)).includes("fresh.txt"),
    );
    await fillForm({ "files-path": "/missing" }, bar);
    await until("the missing path said", async () =>
      (
        await evaluate(
          `document.querySelector(${json(`${tabOf(r1)} [data-files-error]`)})?.textContent ?? ""`,
        )
      ).includes("no such file"),
    );
    if (
      (await shownFolder(r1)) !== "/" ||
      !(await names(r1)).includes("fresh.txt")
    )
      fail("a missing path moved the listing");
    step(
      "the path box, a folder, Up and Refresh list; a missing path says so and the listing stays",
    );

    // A narrow tab: the buttons are their icons, so the names keep their room
    // and the toolbar fits.
    const narrowTab = (width) =>
      evaluate(`(() => {
        const tab = document.querySelector(${json(tabOf(r1))});
        tab.style.width = ${json(width)};
        const bar = tab.querySelector("form");
        const labels = [...tab.querySelectorAll("form .label, td.actions .label")];
        const names = [...tab.querySelectorAll("tbody td.name")];
        return {
          words: labels.filter((each) => each.getBoundingClientRect().width > 1).length,
          labels: labels.length,
          name: Math.min(...names.map((each) => each.getBoundingClientRect().width)),
          sideways: bar.scrollWidth - bar.clientWidth,
          nameless: [...tab.querySelectorAll("form button, td.actions button")].filter(
            (each) => !each.textContent.trim() && !each.getAttribute("aria-label"),
          ).length,
        };
      })()`);
    const narrowed = await narrowTab("44rem");
    if (
      narrowed.words !== 0 ||
      narrowed.labels === 0 ||
      narrowed.name < 100 ||
      narrowed.sideways > 0 ||
      narrowed.nameless !== 0
    )
      fail(`a narrow Files tab shows ${json(narrowed)}`);
    const widened = await narrowTab("");
    if (widened.labels !== narrowed.labels)
      fail(`the Files tab shows ${json(widened)} at its width again`);
    step(
      "a narrow Files tab shows its buttons as icons: the names stay readable and the toolbar fits",
    );

    // Rename, a rename onto an existing name, new folder, delete.
    const entryAction = (host, name, action) =>
      `${tabOf(host)} [data-files-entry="${name}"] [data-files-entry-action=${action}]`;
    const nameForm = (host) => `${tabOf(host)} [data-files-name-form]`;
    await clickOn(entryAction(r1, "notes.txt", "rename"));
    await until("the rename form", () => exists(nameForm(r1)));
    await fillForm({ "files-name": "renamed.txt" }, nameForm(r1));
    await until("renamed.txt listed", async () =>
      (await names(r1)).includes("renamed.txt"),
    );
    if (!existsSync(local("renamed.txt")) || existsSync(local("notes.txt")))
      fail("the rename did not reach the device");
    await clickOn(entryAction(r1, "renamed.txt", "rename"));
    await until("the rename form", () => exists(nameForm(r1)));
    await fillForm({ "files-name": "b.cfg" }, nameForm(r1));
    await until("the existing name said", async () =>
      (
        await evaluate(
          `document.querySelector(${json(`${tabOf(r1)} [data-files-error]`)})?.textContent ?? ""`,
        )
      ).includes("exists already"),
    );
    if (
      !existsSync(local("renamed.txt")) ||
      readFileSync(local("b.cfg"), "utf8") !== "b"
    )
      fail("a rename onto an existing name changed something");
    await clickOn(`${tabOf(r1)} [data-files-action=new-folder]`);
    await until("the new folder form", () => exists(nameForm(r1)));
    await fillForm({ "files-name": "made" }, nameForm(r1));
    await until("made listed", async () => (await names(r1)).includes("made"));
    await clickOn(entryAction(r1, "fresh.txt", "delete"));
    await until(
      "fresh.txt deleted",
      async () => !(await names(r1)).includes("fresh.txt"),
    );
    await clickOn(entryAction(r1, "made", "delete"));
    await until(
      "made deleted",
      async () => !(await names(r1)).includes("made"),
    );
    if (existsSync(local("fresh.txt")) || existsSync(local("made")))
      fail("the deletes did not reach the device");
    step(
      "rename, new folder and delete work on the device; a rename onto an existing name shows the core's message",
    );

    // Production: its colour and mark, and each change asks first, Cancel
    // focused.
    await contextMenu(prod);
    await until("Files in the context menu", () =>
      exists("[role=menu] [data-menu=files]"),
    );
    await clickOn("[role=menu] [data-menu=files]");
    await listed(prod, "/");
    const prodTab = await evaluate(
      `document.querySelector(${json(tabOf(prod))}).closest(".slot").dataset.tab`,
    );
    if (
      !(await exists(
        `[data-tab-bar] [data-tab="${prodTab}"][data-environment=production] [data-tab-production]`,
      ))
    )
      fail("the production host's Files tab has no production colour and mark");
    const confirm = `${tabOf(prod)} [data-files-confirm]`;
    const cancelFocused = () =>
      until("Cancel focused", () =>
        evaluate(
          `document.activeElement === document.querySelector(${json(`${confirm} [data-files-confirm-action=cancel]`)})`,
        ),
      );
    await clickOn(entryAction(prod, "b.cfg", "delete"));
    await cancelFocused();
    await screenshot("files-production");
    await clickOn(`${confirm} [data-files-confirm-action=cancel]`);
    await until("the question gone", async () => !(await exists(confirm)));
    if (!existsSync(local("b.cfg"))) fail("Cancel deleted b.cfg");
    await clickOn(`${tabOf(prod)} [data-files-action=new-folder]`);
    await until("the new folder form", () => exists(nameForm(prod)));
    await fillForm({ "files-name": "prod-made" }, nameForm(prod));
    await cancelFocused();
    await clickOn(`${confirm} [data-files-confirm-action=cancel]`);
    await clickOn(entryAction(prod, "renamed.txt", "rename"));
    await until("the rename form", () => exists(nameForm(prod)));
    await fillForm({ "files-name": "prod.txt" }, nameForm(prod));
    await cancelFocused();
    await clickOn(`${confirm} [data-files-confirm-action=confirm]`);
    await until("prod.txt listed", async () =>
      (await names(prod)).includes("prod.txt"),
    );
    await clickOn(entryAction(prod, "b.cfg", "delete"));
    await cancelFocused();
    await clickOn(`${confirm} [data-files-confirm-action=confirm]`);
    await until(
      "b.cfg deleted",
      async () => !(await names(prod)).includes("b.cfg"),
    );
    if (
      existsSync(local("prod-made")) ||
      existsSync(local("b.cfg")) ||
      !existsSync(local("prod.txt"))
    )
      fail("production's answers were not followed");
    step(
      "a production host's Files tab has its colour and mark; rename, delete and new folder ask first with Cancel focused",
    );

    // A session's menu and its tab's menu; a cut connection; closing.
    await closeFilesTab(r1);
    await doubleClick(row(r1));
    await until("files-r1's terminal", async () =>
      (await screen()).includes("test-ssh$"),
    );
    const sessionTab = await evaluate(
      `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
    );
    await sessionAction(evaluate, "files");
    await listed(r1, "/flash");
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${sessionTab}"]`, {
      button: "right",
    });
    await until("the tab's menu", () => exists("[data-session-actions]"));
    if (!(await menuEntries(evaluate)).includes("files"))
      fail("the session tab's menu offers no Files");
    await clickOn("[data-session-actions] [data-session-action=files]");
    await until(
      "the menu closed",
      async () => !(await exists("[data-session-actions]")),
    );
    if ((await filesTabs(r1)) !== 1)
      fail(`files-r1 has ${await filesTabs(r1)} Files tabs`);
    step("a session's menu and its tab's menu open its host's one Files tab");

    const terminal = async (command, expect) => {
      await clickOn(`[data-tab-bar] [data-tab="${sessionTab}"]`);
      await until("the terminal shown", () =>
        exists(`.slot[data-tab="${sessionTab}"][data-active]`),
      );
      await type(`${command}\r`);
      await until(`${expect} in the terminal`, async () =>
        (await screen()).includes(expect),
      );
    };
    await terminal("show sftp", "sftp connections: 2");
    await terminal("cut sftp", "cut 2 sftp connections");
    for (const host of [r1, prod]) {
      await until(
        `${host}'s lost connection said`,
        async () =>
          (await filesState(host)) === "lost" &&
          (await reason(host)).includes("going down"),
      );
    }
    if (
      !(await exists(
        `[data-tab-bar] [data-tab="${sessionTab}"][data-tab-state=connected]`,
      ))
    )
      fail("cutting the files connections cut the terminal");
    const r1Tab = await evaluate(
      `document.querySelector(${json(tabOf(r1))}).closest(".slot").dataset.tab`,
    );
    await clickOn(`[data-tab-bar] [data-tab="${r1Tab}"]`);
    // The tab is shown before its button is clicked.
    await until("files-r1's tab shown", () =>
      exists(`.slot[data-tab="${r1Tab}"]:not([hidden])`),
    );
    await clickOn(`${tabOf(r1)} [data-files-action=reconnect]`);
    await listed(r1, "/flash");
    step(
      "a cut connection says so with its reason; Reconnect lists again; the terminal stays connected",
    );

    await terminal("show sftp", "sftp connections: 1");
    await closeFilesTab(prod);

    // A narrow Files tab (#666): its toolbar is one row without a scrollbar
    // (on Linux that one took the clicks), and the wheel moves it.
    await clickOn(`[data-tab-bar] [data-tab="${r1Tab}"]`);
    await until("files-r1's tab shown", () =>
      exists(`.slot[data-tab="${r1Tab}"]:not([hidden])`),
    );
    await paneTool(
      evaluate,
      `document.querySelector('[data-tab-bar] [data-tab="${r1Tab}"]').closest("[data-tab-bar]")`,
      "split-right",
      "the Files tab's pane",
    );
    await until("the Files tab in a pane of its own", () =>
      evaluate(
        `document.querySelector('[data-tab-bar] [data-tab="${r1Tab}"]').closest("[data-tab-bar]").querySelectorAll("[data-tab]").length === 1`,
      ),
    );
    const toolbar = `${tabOf(r1)} form.bar`;
    await still(evaluate, toolbar, "the narrow Files toolbar");
    const measureToolbar = () =>
      evaluate(`(() => {
        const bar = document.querySelector(${json(toolbar)});
        const box = bar.getBoundingClientRect();
        return {
          x: box.x + box.width / 2,
          y: box.y + box.height / 2,
          at: bar.scrollLeft,
          hidden: bar.scrollWidth - bar.clientWidth,
          scrollbar: bar.offsetHeight - bar.clientHeight,
        };
      })()`);
    const narrow = await measureToolbar();
    if (narrow.hidden <= 0 || narrow.at !== 0 || narrow.scrollbar !== 0)
      fail(`the narrow Files toolbar measures ${json(narrow)}`);
    await screenshot("files-narrow");
    await devtools.send("Input.dispatchMouseEvent", {
      type: "mouseWheel",
      x: narrow.x,
      y: narrow.y,
      deltaX: 0,
      deltaY: 2000,
    });
    await until("the toolbar moved to its end by the wheel", async () => {
      const now = await measureToolbar();
      return now.at >= now.hidden - 1 || Promise.reject(json(now));
    });
    await reachable(evaluate, `${toolbar} [data-files-action=download]`);
    step(
      "the toolbar of a narrow Files tab is one row with no scrollbar, and the wheel moved it to its last button",
    );
    await closeFilesTab(r1);
    await terminal("show sftp", "sftp connections: 0");
    if (
      !(await exists(
        `[data-tab-bar] [data-tab="${sessionTab}"][data-tab-state=connected]`,
      ))
    )
      fail("closing the Files tabs touched the terminal");
    step(
      "closing a Files tab closes its connection (the server sees it go); the terminal is unaffected",
    );

    // A login typed in the tab (#453) connects again without being typed,
    // but goes to a changed address only once the terminal's card is
    // answered; Stop leaves the tab as it was. Nothing answers at 127.0.0.2,
    // so the login is still there for the way back.
    const moveTyped = async (address) => {
      writeFileSync(typedFile, `address: ${address}\nport: ${SSH_PORT}\n`);
      await until(`the move to ${address} seen`, () =>
        evaluate(
          `document.querySelector(${json(row(typed))})?.title.includes(${json(address)}) ?? false`,
        ),
      );
    };
    const typedCheck = `${tabOf(typed)} [data-address-check]`;
    const reconnectAsked = async () => {
      await clickOn(`${tabOf(typed)} [data-files-action=reconnect]`);
      await until("the address question over the Files tab", () =>
        exists(typedCheck),
      );
    };
    await contextMenu(typed);
    await until("Files in the context menu", () =>
      exists("[role=menu] [data-menu=files]"),
    );
    await clickOn("[role=menu] [data-menu=files]");
    await typeLogin(typed);
    await listed(typed, "/");
    const typedTab = await evaluate(
      `document.querySelector(${json(tabOf(typed))}).closest(".slot").dataset.tab`,
    );
    await terminal("cut sftp", "cut 1 sftp connections");
    await until(
      "the typed login's lost connection said",
      async () => (await filesState(typed)) === "lost",
    );
    await clickOn(`[data-tab-bar] [data-tab="${typedTab}"]`);
    await until("files-typed's tab shown", () =>
      exists(`.slot[data-tab="${typedTab}"]:not([hidden])`),
    );
    await moveTyped("127.0.0.2");
    await reconnectAsked();
    const typedAsked = await evaluate(
      `document.querySelector(${json(typedCheck)}).textContent`,
    );
    if (
      !typedAsked.includes(
        `files-typed was 127.0.0.1 port ${SSH_PORT} and is now 127.0.0.2 port ${SSH_PORT}`,
      ) ||
      !typedAsked.includes("The password you typed")
    )
      fail(`the Files tab's address question says: ${typedAsked}`);
    await screenshot("files-address-changed");
    await clickOn(`${typedCheck} [data-address-check=stop]`);
    await until(
      "the Files tab's question gone",
      async () => !(await exists(typedCheck)),
    );
    if ((await filesState(typed)) !== "lost" || !(await names(typed)).length)
      fail("Stop did not leave the Files tab as it was");
    await reconnectAsked();
    await clickOn(`${typedCheck} [data-address-check=go]`);
    await until(
      "the try at 127.0.0.2 ended",
      async () => (await filesState(typed)) === "failed",
    );
    await moveTyped("127.0.0.1");
    await reconnectAsked();
    await clickOn(`${typedCheck} [data-address-check=go]`);
    await listed(typed, "/");
    await closeFilesTab(typed);
    step(
      "a login typed in the Files tab connects again unasked, and to a changed address only after the question (Stop leaves the tab as it was)",
    );

    // From a session window (#167): the Files tab opens in that window,
    // with a connection of its own and the tab's features; an upload there;
    // closing the window asks while a transfer runs.
    const there = await moveToNewWindow(evaluate, "files-r1");
    const inWindow = (expression) => there.evaluate(expression);
    const windowTab = tabOf(r1);
    const windowState = () =>
      inWindow(
        `document.querySelector(${json(windowTab)})?.dataset.filesState ?? null`,
      );
    const windowFolder = () =>
      inWindow(
        `document.querySelector(${json(`${windowTab} [data-files-folder]`)})?.dataset.filesFolder ?? null`,
      );
    const windowNames = () =>
      inWindow(
        `[...document.querySelectorAll(${json(`${windowTab} [data-files-entry]`)})].map((r) => r.dataset.filesEntry)`,
      );
    const windowTransfers = () =>
      inWindow(
        `[...document.querySelectorAll(${json(`${windowTab} [data-transfer]`)})].map((r) => r.dataset.transferState)`,
      );
    const windowTabs = () => tabsIn(there.evaluate);
    const terminalTab = (await windowTabs()).find(
      (each) => each.name === "files-r1",
    ).id;
    // Types into the window's page, as the keyboard does.
    const typeInWindow = async (text) => {
      for (const char of text) {
        const key =
          char === "\r"
            ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
            : { key: char };
        await there.devtools.send("Input.dispatchKeyEvent", {
          type: "keyDown",
          text: char,
          ...key,
        });
        await there.devtools.send("Input.dispatchKeyEvent", {
          type: "keyUp",
          ...key,
        });
      }
    };
    // The terminal is shown and given the keys back before typing in it.
    const windowTerminal = async (command, expect) => {
      await mouseClick(there.evaluate, `[role=tab][data-tab="${terminalTab}"]`);
      await until("the window's terminal shown", () =>
        inWindow(
          `!!document.querySelector('.slot[data-tab="${terminalTab}"][data-active]')`,
        ),
      );
      await inWindow(
        `document.querySelector('.slot[data-tab="${terminalTab}"] .terminal textarea').focus()`,
      );
      await typeInWindow(`${command}\r`);
      await until(`${expect} in the window's terminal`, async () =>
        (
          await screenOf(there.evaluate, `.slot[data-tab="${terminalTab}"]`)
        ).includes(expect),
      );
    };
    const showWindowFiles = async () => {
      const files = await inWindow(
        `document.querySelector(${json(windowTab)})?.closest(".slot")?.dataset.tab ?? null`,
      );
      await mouseClick(there.evaluate, `[role=tab][data-tab="${files}"]`);
      await until("the window's Files tab shown", () =>
        inWindow(
          `!!document.querySelector('.slot[data-tab="${files}"]:not([hidden])')`,
        ),
      );
    };
    // Files dropped on the window's Files tab, as Tauri delivers them.
    const dropInWindow = async (paths) => {
      const position = await inWindow(`(() => {
        const box = document.querySelector(${json(windowTab)}).getBoundingClientRect();
        const ratio = window.devicePixelRatio || 1;
        return { x: (box.left + box.width / 2) * ratio, y: (box.top + box.height / 2) * ratio };
      })()`);
      for (const [event, payload] of [
        ["tauri://drag-enter", { paths, position }],
        ["tauri://drag-over", { position }],
        ["tauri://drag-drop", { paths, position }],
      ])
        await inWindow(
          `window.__TAURI_INTERNALS__.invoke("plugin:event|emit_to", { target: { kind: "Webview", label: ${json(there.label)} }, event: ${json(event)}, payload: ${json(payload)} })`,
        );
    };
    const windowUp = join(userData, "window-up.cfg");
    const windowBig = join(userData, "window-big.bin");
    writeFileSync(windowUp, "hostname window-up\n");
    writeFileSync(windowBig, Buffer.alloc(8 * 1024 * 1024, 7));

    await sessionAction(there.evaluate, "files", SHOWN_SESSION);
    // Opening Files selects and shows its tab, as in the main window.
    await until("the window's Files tab selected and shown", () =>
      inWindow(`(() => {
        const slot = document.querySelector(${json(windowTab)})?.closest(".slot");
        if (!slot) return false;
        const tab = document.querySelector('[role=tab][data-tab="' + slot.dataset.tab + '"]');
        const box = slot.getBoundingClientRect();
        return (
          tab?.getAttribute("aria-selected") === "true" &&
          !slot.hidden &&
          box.width > 0 &&
          box.height > 0
        );
      })()`),
    );
    await until(
      "files-r1 listed in the session window",
      async () =>
        (await windowState()) === "connected" &&
        (await windowFolder()) === "/flash",
    );
    if (await exists(tabOf(r1))) fail("the main window showed the Files tab");
    if (!(await windowNames()).includes("boot.bin"))
      fail(`the window lists ${json(await windowNames())}`);
    if (
      !(await inWindow(
        `!!document.querySelector(${json(`${windowTab} [data-files-action=upload]`)}) && !!document.querySelector(${json(`${windowTab} [data-files-action=upload-folder]`)})`,
      ))
    )
      fail("the window's Files tab lacks the upload buttons");
    step(
      "from a session window the Files tab opens in that window with a listing of its own, not in the main window",
    );

    await dropInWindow([windowUp]);
    await until("the upload in the session window done", async () =>
      (await windowTransfers()).includes("done"),
    );
    if (
      readFileSync(join(sftpFolder, "flash/window-up.cfg"), "utf8") !==
      "hostname window-up\n"
    )
      fail("window-up.cfg did not reach the device");
    await until("window-up.cfg listed in the window", async () =>
      (await windowNames()).includes("window-up.cfg"),
    );
    rmSync(join(sftpFolder, "flash/window-up.cfg"));
    step(
      "an upload dropped on the Files tab of a session window reached the device and shows in its listing",
    );

    // A transfer held part way: closing the window asks about it.
    await windowTerminal("hold sftp 1048576", "sftp held from 1048576");
    // Two windows on one host (#348): a Files tab on files-r1 in the main
    // window too, opened after the window's, so the host's transfers go
    // over its connection; the window's upload below runs over it.
    await clickOn(row(r1));
    await showDetails(evaluate);
    await until("Files in the details", () => exists(".side [data-menu-open]"));
    await hostAction(evaluate, "data-open-files");
    await listed(r1, "/flash");
    await showWindowFiles();
    const doneBefore = (await windowTransfers()).length;
    await dropInWindow([windowBig]);
    await until(
      "the big upload running in the window",
      async () =>
        (await windowTransfers()).length > doneBefore &&
        (await windowTransfers()).at(-1) === "running",
    );
    await closeFilesTab(r1);
    await sleep(1000);
    if ((await windowTransfers()).at(-1) !== "running")
      fail(
        `closing the main window's Files tab on the host stopped the window's upload: ${json(await windowTransfers())}`,
      );
    step(
      "two windows with a Files tab on one host: closing the main window's tab left the session window's upload running",
    );
    await closeWithButton(there.evaluate);
    await until("the close question with the transfer", () =>
      inWindow(
        `document.querySelector("[data-confirm-close-window]")?.dataset.closeWindowTransfers === "1"`,
      ),
    );
    const askedClose = await inWindow(
      `document.querySelector("[data-confirm-close-window]").textContent`,
    );
    if (!/1 transfer is running or waiting in Files tabs/.test(askedClose))
      fail(`the close question says: ${askedClose}`);
    if (screenshot) await screenshot("session-window-files-close-question");
    await mouseClick(there.evaluate, `[data-close-window=cancel]`);
    await until(
      "the close question gone",
      async () =>
        !(await inWindow(
          `!!document.querySelector("[data-confirm-close-window]")`,
        )),
    );
    await sleep(500);
    if (!(await windowOpen(there.label)))
      fail("Cancel closed the session window");
    if ((await windowTransfers()).at(-1) !== "running")
      fail("Cancel did not leave the transfer running");
    step(
      "closing a session window while its Files tab has a transfer running asked, naming it; Cancel kept the window and the transfer going",
    );

    // The tab's own close question (ConfirmClose files) over its pane.
    await showWindowFiles();
    const windowFilesTab = await inWindow(
      `document.querySelector(${json(windowTab)})?.closest(".slot")?.dataset.tab ?? null`,
    );
    await mouseClick(
      there.evaluate,
      `[role=tab][data-tab="${windowFilesTab}"] [data-tab-close]`,
    );
    await until("the Files tab's close question in the window", () =>
      inWindow(
        `document.querySelector("[data-confirm-close][data-confirm-transfers]")?.dataset.confirmTransfers === "1"`,
      ),
    );
    await mouseClick(there.evaluate, `[data-confirm=cancel]`);
    await until(
      "the Files tab's question gone",
      async () =>
        !(await inWindow(`!!document.querySelector("[data-confirm-close]")`)),
    );
    if (!(await inWindow(`!!document.querySelector(${json(windowTab)})`)))
      fail("Cancel closed the window's Files tab");
    if ((await windowTransfers()).at(-1) !== "running")
      fail("Cancel on the Files tab's question stopped the transfer");
    step(
      "closing the Files tab of a session window while a transfer runs asked over its pane, naming the transfer; Cancel kept the tab and the transfer going",
    );

    await windowTerminal("release sftp", "sftp released");
    await until(
      "the big upload done",
      async () => (await windowTransfers()).at(-1) === "done",
    );
    rmSync(join(sftpFolder, "flash/window-big.bin"), { force: true });
    // With nothing to lose, only the session is asked about: Dock back
    // closes the window with its Files tab, the terminal comes back.
    await closeWithButton(there.evaluate);
    await until("the close question for the session", () =>
      inWindow(
        `document.querySelector("[data-confirm-close-window]")?.dataset.closeWindowTransfers === "0"`,
      ),
    );
    await mouseClick(there.evaluate, `[data-close-window=dock]`, {
      mayClose: true,
    });
    there.devtools.close();
    await until(
      `${there.label} closed`,
      async () => !(await windowOpen(there.label)),
    );
    step(
      "once the transfer ended the window's close question was about the session only; Dock back closed the window with its Files tab",
    );

    // Not offered: telnet and serial hosts, quick connections.
    for (const host of ["Files/files-telnet.yaml", "Files/files-serial.yaml"]) {
      await contextMenu(host);
      // The host's settings are resolved meanwhile.
      await sleep(500);
      if (await exists("[role=menu] [data-menu=files]"))
        fail(`${host}'s context menu offers Files`);
      await closeMenu();
      await clickOn(row(host));
      await showDetails(evaluate);
      await sleep(500);
      if (await hostActionOffered(evaluate, "data-open-files"))
        fail(`${host}'s details offer Files`);
    }
    // The active pane's new-tab button (folded into "…" when narrow).
    await paneTool(
      evaluate,
      `document.querySelector('[data-tab-bar] [data-tab="' + document.querySelector("${SHOWN_SESSION}").dataset.tab + '"]').closest("[data-tab-bar]")`,
      "new-tab",
      "the terminal's pane",
    );
    // Its own form: the details sheet left open has forms too.
    await until("the quick-connect form", () =>
      exists("form input[name=host]"),
    );
    await fillForm(
      {
        host: "127.0.0.1",
        port: String(SSH_PORT),
        username: USERNAME,
        password: PASSWORD,
      },
      "form:has(input[name=host])",
    );
    await until("the quick connection", async () =>
      (await screen()).includes("test-ssh$"),
    );
    await mouseClick(evaluate, `${SHOWN_SESSION} [data-session-menu]`);
    await until("the session's menu", () => exists("[data-session-actions]"));
    if ((await menuEntries(evaluate)).includes("files"))
      fail("a quick connection offers Files");
    await closeMenu();
    const quickTab = await evaluate(
      `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
    );
    // files-r1's terminal came back from its window in a new tab.
    const docked = (await tabsIn(evaluate)).find(
      (each) => each.name === "files-r1",
    );
    if (!docked) fail("files-r1's terminal did not come back");
    for (const tab of [quickTab, docked.id]) {
      await clickOn(`[data-tab-bar] [data-tab="${tab}"] [data-tab-close]`);
      await until("the close question", () => exists("[data-confirm=close]"));
      await clickOn("[data-confirm=close]");
      await until(
        "the session's tab closed",
        async () => !(await exists(`.slot[data-tab="${tab}"]`)),
      );
    }
    step(
      "Files is not offered for telnet or serial hosts, nor for a quick connection",
    );
  } finally {
    if (savedKnownHosts === null) rmSync(knownHosts, { force: true });
    else writeFileSync(knownHosts, savedKnownHosts);
    if (savedPlatforms === null) rmSync(platformsFile, { force: true });
    else writeFileSync(platformsFile, savedPlatforms);
    rmSync(folder, { recursive: true, force: true });
    rmSync(typedFile, { force: true });
  }
}

/**
 * The Files tab's transfers (#106), after `filesTab` (its `files-login`
 * profile stays): uploads by the Upload button and by files dropped on the
 * tab (sent as the event Tauri delivers; a drop elsewhere does nothing)
 * into the folder shown, the listing refreshed; the question over files of
 * the same name (one for several), Cancel and Replace; downloads of ticked
 * files into a folder picked, remembered for the next, asking over a local
 * file; a production host's question with Cancel focused; the transfer
 * list (progress, speed, waiting order, Remove, Cancel with the partial
 * file's fate, MD5 and SHA-256 copied); a transfer going on while the
 * terminal is shown; closing the tab and the main window while one runs
 * asking first, Cancel keeping everything; and a device with SCP only: the
 * form, sent to and fetched from typed paths, a drop filling the file, the
 * line that an existing file is replaced, a refusal with its hint, and a
 * typed login whose one-time code each send asks again over the form
 * (#109), Cancel failing that send alone.
 *
 * The system's file and folder dialogs are answered in the page, on the
 * IPC protocol (DevTools cannot click them); the buttons that open them
 * are clicked.
 * The test shell's `hold sftp` keeps a transfer running.
 */
export async function fileTransfers({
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
  const folder = join(workspace, "Transfers");
  const platformsFile = join(workspace, "_platforms.yaml");
  const knownHosts = join(appData, "known_hosts");
  const savedKnownHosts = existsSync(knownHosts)
    ? readFileSync(knownHosts, "utf8")
    : null;
  const savedPlatforms = existsSync(platformsFile)
    ? readFileSync(platformsFile, "utf8")
    : null;
  const r1 = "Transfers/xfer-r1.yaml";
  const prod = "Transfers/xfer-prod.yaml";
  const scp = "Transfers/xfer-scp.yaml";
  // On a built-in platform with a checksum command (#166).
  const verifyHost = "Transfers/xfer-verify.yaml";
  // At the top, out of the folder's profile: a typed login.
  const otp = "xfer-otp.yaml";
  const otpFile = join(workspace, otp);
  const tabOf = (host) => `.slot.view [data-view=files][data-host="${host}"]`;
  const row = (host) => `nav [data-host="${host}"]`;
  const localFolder = join(userData, "transfers-local");
  const into = join(userData, "transfers-downloads");
  const fetched = join(userData, "transfers-fetched");
  const localFile = (name) => join(localFolder, name);
  const remote = (path) => join(sftpFolder, path);
  const md5 = (path) =>
    createHash("md5").update(readFileSync(path)).digest("hex");
  const sha256 = (path) =>
    createHash("sha256").update(readFileSync(path)).digest("hex");
  const filesState = (host) =>
    evaluate(
      `document.querySelector(${json(tabOf(host))})?.dataset.filesState ?? null`,
    );
  const names = (host) =>
    evaluate(
      `[...document.querySelectorAll(${json(`${tabOf(host)} [data-files-entry]`)})].map((r) => r.dataset.filesEntry)`,
    );
  /** The transfer rows of `host`'s tab, in order. */
  const transfers = (host) =>
    evaluate(`[...document.querySelectorAll(${json(`${tabOf(host)} [data-transfer]`)})].map((r) => ({
      id: r.dataset.transfer,
      name: r.dataset.transferName,
      direction: r.dataset.direction,
      state: r.dataset.transferState,
      text: r.textContent.replace(/\\s+/g, " ").trim(),
    }))`);
  const transferAt = (host, index) => async () =>
    (await transfers(host))[index] ?? null;
  const ended = async (host, index, state) => {
    const seen = await until(
      `transfer ${index} of ${host} ${state}`,
      async () => {
        const each = await transferAt(host, index)();
        return each &&
          !["waiting", "connecting", "running", "verifying"].includes(
            each.state,
          )
          ? each
          : null;
      },
    );
    if (seen.state !== state)
      fail(`transfer ${index} of ${host} ended ${seen.state}: ${seen.text}`);
    return seen;
  };
  /** The selector of `host`'s transfer at `index`, and `inner` in it. */
  const transferSelector = async (host, index, inner = "") => {
    const each = (await transfers(host))[index];
    if (!each) fail(`${host} has no transfer ${index}`);
    return `${tabOf(host)} [data-transfer="${each.id}"] ${inner}`.trim();
  };
  /** Answers the next system file dialogs with `answers`, in order, and
   * keeps what each was asked with. Tauri's own `invoke` cannot be
   * replaced, so its request on the IPC protocol is answered (the page's
   * `fetch`, looked up at each call). */
  const answerDialogs = (answers) =>
    evaluate(`(() => {
      if (!window.__smokeFetch) {
        window.__smokeFetch = window.fetch;
        window.fetch = async (url, init) => {
          if (String(url).includes(encodeURIComponent("plugin:dialog|open"))) {
            try {
              window.__smokeDialogs.push(JSON.parse(init.body).options ?? null);
            } catch {
              window.__smokeDialogs.push(null);
            }
            return new Response(JSON.stringify(window.__smokeAnswers.shift() ?? null), {
              headers: { "Tauri-Response": "ok", "Content-Type": "application/json" },
            });
          }
          return window.__smokeFetch(url, init);
        };
      }
      window.__smokeAnswers = ${json(answers)};
      window.__smokeDialogs = [];
      return window.fetch !== window.__smokeFetch;
    })()`);
  const dialogsAsked = () => evaluate(`window.__smokeDialogs`);
  /** Files dropped from Explorer on the middle of `selector`, as Tauri
   * delivers it: drag-enter, drag-over and drag-drop, in physical pixels. */
  const drop = async (selector, paths) => {
    const position = await evaluate(`(() => {
      const box = document.querySelector(${json(selector)}).getBoundingClientRect();
      const ratio = window.devicePixelRatio || 1;
      return { x: (box.left + box.width / 2) * ratio, y: (box.top + box.height / 2) * ratio };
    })()`);
    for (const [event, payload] of [
      ["tauri://drag-enter", { paths, position }],
      ["tauri://drag-over", { position }],
      ["tauri://drag-drop", { paths, position }],
    ])
      await evaluate(
        `window.__TAURI_INTERNALS__.invoke("plugin:event|emit_to", { target: { kind: "Webview", label: "main" }, event: ${json(event)}, payload: ${json(payload)} })`,
      );
  };
  const question = (host) => `${tabOf(host)} [data-files-transfer-confirm]`;
  const focused = (selector) =>
    evaluate(
      `document.activeElement === document.querySelector(${json(selector)})`,
    );
  const openFiles = async (host) => {
    await mouseClick(evaluate, row(host), { button: "right" });
    await until("Files in the context menu", () =>
      exists("[role=menu] [data-menu=files]"),
    );
    await clickOn("[role=menu] [data-menu=files]");
  };
  const listed = (host, where) =>
    until(
      `${host}'s files listed in ${where}`,
      async () =>
        (await filesState(host)) === "connected" &&
        (await evaluate(
          `document.querySelector(${json(`${tabOf(host)} [data-files-folder]`)})?.dataset.filesFolder`,
        )) === where,
    );
  const tabIdOf = (selector) =>
    evaluate(
      `document.querySelector(${json(selector)})?.closest(".slot")?.dataset.tab ?? null`,
    );
  const showTab = async (tab) => {
    await clickOn(`[data-tab-bar] [data-tab="${tab}"]`);
    await until("the tab shown", () =>
      exists(`.slot[data-tab="${tab}"]:not([hidden])`),
    );
  };

  rmSync(localFolder, { recursive: true, force: true });
  rmSync(into, { recursive: true, force: true });
  rmSync(fetched, { recursive: true, force: true });
  mkdirSync(localFolder, { recursive: true });
  mkdirSync(into, { recursive: true });
  mkdirSync(fetched, { recursive: true });
  rmSync(remote("xfer"), { recursive: true, force: true });
  mkdirSync(remote("xfer"), { recursive: true });
  mkdirSync(join(scpFolder, "scp"), { recursive: true });
  writeFileSync(localFile("up1.cfg"), "hostname up1\n");
  writeFileSync(localFile("up2.cfg"), "hostname up2\n");
  writeFileSync(localFile("up3.cfg"), "hostname up3\n");
  writeFileSync(localFile("wait.txt"), "waited\n");
  // Big enough to be held part way (`hold sftp`).
  const big = Buffer.alloc(8 * 1024 * 1024);
  for (let i = 0; i < big.length; i += 4096) big[i] = i % 251;
  writeFileSync(localFile("big.bin"), big);

  let terminalTab = null;
  const terminal = async (command, expect) => {
    await showTab(terminalTab);
    await type(`${command}\r`);
    await until(`${expect} in the terminal`, async () =>
      (await screen()).includes(expect),
    );
  };

  try {
    writeFileSync(
      platformsFile,
      `${savedPlatforms ?? ""}smoke-xfer:\n  prompt: 'test-ssh\\$ '\n  file_folder: /xfer\nsmoke-scp:\n  prompt: 'test-ssh\\$ '\n  file_folder: /scp\n`,
    );
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "_folder.yaml"),
      `credential_profile: files-login\nport: ${SSH_PORT}\nplatform: smoke-xfer\n`,
    );
    writeFileSync(join(folder, "xfer-r1.yaml"), "address: 127.0.0.1\n");
    writeFileSync(
      join(folder, "xfer-prod.yaml"),
      "address: 127.0.0.1\nenvironment: production\n",
    );
    writeFileSync(
      join(folder, "xfer-verify.yaml"),
      "address: 127.0.0.1\nplatform: srlinux\n",
    );
    writeFileSync(
      join(folder, "xfer-scp.yaml"),
      `address: 127.0.0.1\nport: ${SCP_PORT}\nplatform: smoke-scp\n`,
    );
    const folderRow = 'nav button[data-item=folder][data-path="Transfers"]';
    await until("the Transfers folder in the tree", () => exists(folderRow));
    await expandFolder(evaluate, folderRow);
    await until("the transfer hosts in the tree", () => exists(row(scp)));
    await until("the verified host in the tree", () => exists(row(verifyHost)));
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the transfer hosts");

    // A terminal to the same server, for its test shell's commands.
    await doubleClick(row(r1));
    await until("xfer-r1's terminal", async () =>
      (await screen()).includes("test-ssh$"),
    );
    terminalTab = await tabIdOf(SHOWN_SESSION);

    // Upload by the button: the dialog's two files go into /xfer.
    await openFiles(r1);
    await listed(r1, "/xfer");
    if (!(await answerDialogs([[localFile("up1.cfg"), localFile("up2.cfg")]])))
      fail("the file dialog could not be answered");
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    await ended(r1, 0, "done");
    await ended(r1, 1, "done");
    if (await exists(question(r1)))
      fail("an upload of new files on a lab host asked");
    await until(
      "the uploads listed",
      async () => json(await names(r1)) === json(["up1.cfg", "up2.cfg"]),
    );
    if (readFileSync(remote("xfer/up1.cfg"), "utf8") !== "hostname up1\n")
      fail("up1.cfg did not reach the device");
    const asked = (await dialogsAsked())[0];
    if (!asked?.multiple) fail(`the upload dialog was ${json(asked)}`);
    const hashOf = (kind) =>
      transferSelector(r1, 0, `[data-transfer-hash=${kind}]`).then((selector) =>
        evaluate(
          `document.querySelector(${json(selector)})?.querySelector("code")?.textContent ?? ""`,
        ),
      );
    if ((await hashOf("md5")) !== md5(localFile("up1.cfg")))
      fail("the upload's MD5 is not the file's");
    if ((await hashOf("sha256")) !== sha256(localFile("up1.cfg")))
      fail("the upload's SHA-256 is not the file's");
    for (const kind of ["md5", "sha256"]) {
      await clickOn(
        await transferSelector(r1, 0, `[data-transfer-hash=${kind}] button`),
      );
      const want =
        kind === "md5"
          ? md5(localFile("up1.cfg"))
          : sha256(localFile("up1.cfg"));
      await until(
        `the ${kind} on the clipboard`,
        () => readClipboard() === want,
      );
    }
    await screenshot("files-uploaded");
    step(
      "Upload puts the files chosen in the folder shown, the listing shows them; the list gives each upload's MD5 and SHA-256, copied with a click",
    );

    // The check on the device (#166): a host on the built-in SR Linux
    // platform runs its checksum command after the upload (the test
    // server answers it for the files in its folder), and the row says
    // Verified with the SHA-256 the device printed, which is the file's.
    await openFiles(verifyHost);
    await until(
      "xfer-verify's files listed",
      async () => (await filesState(verifyHost)) === "connected",
    );
    if (!(await answerDialogs([[localFile("up3.cfg")]])))
      fail("the file dialog could not be answered");
    await clickOn(`${tabOf(verifyHost)} [data-files-action=upload]`);
    await ended(verifyHost, 0, "done");
    const mark = await transferSelector(
      verifyHost,
      0,
      "[data-transfer-verification=verified]",
    );
    if (!(await exists(mark)))
      fail(
        `the upload was not marked verified: ${(await transfers(verifyHost))[0]?.text}`,
      );
    const deviceSum = await evaluate(
      `document.querySelector(${json(`${mark} [data-transfer-checksum=device]`)})?.textContent ?? ""`,
    );
    if (deviceSum !== sha256(localFile("up3.cfg")))
      fail(`the verified checksum was ${deviceSum}, not the file's`);
    await screenshot("files-verified");
    step(
      "An upload on a platform with a checksum command is checked on the device afterwards: the row says Verified with the checksum the device printed, which is the file's",
    );
    rmSync(remote("up3.cfg"), { force: true });

    // Free space (#167): the tab shows what the device says for the folder
    // shown; a file that is larger asks before anything is written, with
    // both numbers, and Try anyway sends it.
    const spaceMark = `${tabOf(verifyHost)} [data-files-space=known]`;
    await until("the free space shown", () => exists(spaceMark));
    const spaceText = await evaluate(
      `document.querySelector(${json(`${tabOf(verifyHost)} [data-files-space]`)}).textContent.replace(/\s+/g, " ").trim()`,
    );
    if (spaceText !== "16 MiB free of 64 MiB")
      fail(`the free space read "${spaceText}"`);
    writeFileSync(localFile("large.bin"), Buffer.alloc(20 * 1024 * 1024, 1));
    if (!(await answerDialogs([[localFile("large.bin")]])))
      fail("the file dialog could not be answered");
    await clickOn(`${tabOf(verifyHost)} [data-files-action=upload]`);
    await ended(verifyHost, 1, "failed");
    const questionMark = `${await transferSelector(verifyHost, 1)} [data-transfer-space-question]`;
    if (!(await exists(questionMark)))
      fail("an upload larger than the free space did not ask");
    const questionText = await evaluate(
      `document.querySelector(${json(questionMark)}).textContent.replace(/\s+/g, " ")`,
    );
    if (!questionText.includes("16 MiB") || !questionText.includes("20 MiB"))
      fail(`the question lacked the numbers: ${questionText}`);
    if (existsSync(remote("large.bin")))
      fail("the file was written before the question was answered");
    await screenshot("files-no-room");
    await clickOn(
      `${await transferSelector(verifyHost, 1)} [data-transfer-action=send-anyway]`,
    );
    await ended(verifyHost, 2, "done");
    if (statSync(remote("large.bin")).size !== 20 * 1024 * 1024)
      fail("Try anyway did not send the whole file");
    rmSync(remote("large.bin"), { force: true });
    step(
      "The Files tab shows the free space of the folder shown; an upload larger than it asks first with both numbers, writes nothing, and Try anyway sends it",
    );
    // The verify host's tab is done with: closed, so later counts of
    // connections hold; the steps below are on r1's Files tab.
    const verifyTab = await tabIdOf(tabOf(verifyHost));
    await clickOn(`[data-tab-bar] [data-tab="${verifyTab}"] [data-tab-close]`);
    await until(
      "the verify host's Files tab closed",
      async () => !(await exists(tabOf(verifyHost))),
    );
    await showTab(await tabIdOf(tabOf(r1)));

    // Drops: elsewhere does nothing; on the tab over an existing name asks
    // once for several, Cancel keeps the device's files, Replace sends.
    const before = (await transfers(r1)).length;
    await drop("nav", [localFile("up3.cfg")]);
    await sleep(500);
    if ((await transfers(r1)).length !== before || (await exists(question(r1))))
      fail("a drop on the tree started an upload");
    writeFileSync(localFile("up1.cfg"), "hostname up1 changed\n");
    await drop(`${tabOf(r1)} [data-files-folder]`, [
      localFile("up1.cfg"),
      localFile("up2.cfg"),
    ]);
    await until("the replace question", () => exists(question(r1)));
    const listedNames = await evaluate(
      `[...document.querySelectorAll(${json(`${question(r1)} [data-files-replace-name]`)})].map((e) => e.dataset.filesReplaceName)`,
    );
    if (json(listedNames) !== json(["up1.cfg", "up2.cfg"]))
      fail(`the replace question lists ${json(listedNames)}`);
    if (await exists(`${question(r1)}[data-environment=production]`))
      fail("a lab host's upload asked as production");
    await screenshot("files-replace-question");
    await clickOn(`${question(r1)} [data-files-transfer-action=cancel]`);
    await until("the question gone", async () => !(await exists(question(r1))));
    if ((await transfers(r1)).length !== before)
      fail("Cancel started an upload");
    if (readFileSync(remote("xfer/up1.cfg"), "utf8") !== "hostname up1\n")
      fail("Cancel replaced up1.cfg");
    await drop(`${tabOf(r1)} [data-files-folder]`, [localFile("up1.cfg")]);
    await until("the replace question again", () => exists(question(r1)));
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await ended(r1, before, "done");
    if (
      readFileSync(remote("xfer/up1.cfg"), "utf8") !== "hostname up1 changed\n"
    )
      fail("Replace did not send up1.cfg");
    step(
      "a drop on the tree does nothing; a drop on the tab over existing names asks once listing them, Cancel keeps the device's files, Replace sends",
    );

    // Download the ticked files into a folder picked; the next download
    // starts there and asks over a local file of that name.
    await clickOn(`${tabOf(r1)} [data-files-select="up1.cfg"]`);
    await clickOn(`${tabOf(r1)} [data-files-select="up2.cfg"]`);
    await answerDialogs([into]);
    let count = (await transfers(r1)).length;
    await clickOn(`${tabOf(r1)} [data-files-action=download]`);
    await ended(r1, count, "done");
    await ended(r1, count + 1, "done");
    if (
      readFileSync(join(into, "up1.cfg"), "utf8") !==
        "hostname up1 changed\n" ||
      readFileSync(join(into, "up2.cfg"), "utf8") !== "hostname up2\n"
    )
      fail("the downloads are not the device's files");
    writeFileSync(join(into, "up2.cfg"), "local edit\n");
    await clickOn(`${tabOf(r1)} [data-files-select="up1.cfg"]`);
    await answerDialogs([into]);
    count = (await transfers(r1)).length;
    await clickOn(`${tabOf(r1)} [data-files-action=download]`);
    await until("the local replace question", () =>
      exists(`${tabOf(r1)} [data-files-transfer-confirm=download]`),
    );
    const folderAsked = (await dialogsAsked())[0];
    if (folderAsked?.defaultPath !== into || !folderAsked?.directory)
      fail(`the second download's folder dialog was ${json(folderAsked)}`);
    if (!(await exists(`${question(r1)} [data-files-replace-name="up2.cfg"]`)))
      fail("the local replace question does not name up2.cfg");
    await clickOn(`${question(r1)} [data-files-transfer-action=cancel]`);
    if (readFileSync(join(into, "up2.cfg"), "utf8") !== "local edit\n")
      fail("Cancel replaced the local file");
    await answerDialogs([into]);
    await clickOn(`${tabOf(r1)} [data-files-action=download]`);
    await until("the local replace question again", () => exists(question(r1)));
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await ended(r1, count, "done");
    if (readFileSync(join(into, "up2.cfg"), "utf8") !== "hostname up2\n")
      fail("Replace did not download up2.cfg");
    step(
      "Download puts the ticked files in the folder picked; the next starts there and asks before replacing a local file",
    );

    // The local pane (#167): browse a local folder beside the device's,
    // upload the ticked files into the device's folder (asking over a name
    // already there) and download the device's selection into the pane's
    // folder with no folder dialog.
    const pane = `${tabOf(r1)} [data-local-pane]`;
    const sameFolder = (a, b) =>
      String(a).replaceAll("/", "\\").toLowerCase() ===
      String(b).replaceAll("/", "\\").toLowerCase();
    const paneFolder = () =>
      evaluate(
        `document.querySelector(${json(pane)})?.dataset.localFolder ?? null`,
      );
    const paneAt = (where) =>
      until(`the local pane in ${where}`, async () =>
        sameFolder(await paneFolder(), where),
      );
    const paneNames = () =>
      evaluate(
        `[...document.querySelectorAll(${json(`${pane} [data-local-entry]`)})].map((r) => r.dataset.localEntry)`,
      );
    if (await exists(pane))
      fail("the local pane showed before it was asked for");
    await clickOn(`${tabOf(r1)} [data-files-action=local-pane]`);
    await until("the local pane", () => exists(pane));
    await until("the local pane listed", () => paneFolder());
    await fillForm({ "local-path": into }, `${pane} form`);
    await paneAt(into);
    for (const each of ["up1.cfg", "up2.cfg"])
      if (!(await paneNames()).includes(each))
        fail(`the local pane lists ${json(await paneNames())}`);
    if (!(await exists(`${tabOf(r1)} [data-files-entry="up1.cfg"]`)))
      fail("the device's listing went with the local pane showing");
    await screenshot("files-local-pane");
    // Up from a folder inside it, and back down by clicking.
    mkdirSync(join(into, "inner"), { recursive: true });
    await clickOn(`${pane} [data-local-action=refresh]`);
    await until("inner listed", async () =>
      (await paneNames()).includes("inner"),
    );
    await clickOn(`${pane} [data-local-open=inner]`);
    await paneAt(join(into, "inner"));
    await clickOn(`${pane} [data-local-action=up]`);
    await paneAt(into);

    // Up: a new name goes straight in; a name the device has asks first.
    writeFileSync(join(into, "pane-up.cfg"), "hostname from the pane\n");
    await clickOn(`${pane} [data-local-action=refresh]`);
    await until("pane-up.cfg listed", async () =>
      (await paneNames()).includes("pane-up.cfg"),
    );
    if (
      !(await evaluate(
        `document.querySelector(${json(`${pane} [data-local-action=upload]`)}).disabled`,
      ))
    )
      fail("Upload was enabled with nothing ticked in the local pane");
    await clickOn(`${pane} [data-local-select="pane-up.cfg"]`);
    count = (await transfers(r1)).length;
    await clickOn(`${pane} [data-local-action=upload]`);
    await ended(r1, count, "done");
    if (
      readFileSync(remote("xfer/pane-up.cfg"), "utf8") !==
      "hostname from the pane\n"
    )
      fail("the pane's file did not reach the device's folder");
    await until("pane-up.cfg on the device", async () =>
      (await names(r1)).includes("pane-up.cfg"),
    );
    writeFileSync(join(into, "up1.cfg"), "pane edit\n");
    await clickOn(`${pane} [data-local-select="pane-up.cfg"]`);
    await clickOn(`${pane} [data-local-select="up1.cfg"]`);
    count = (await transfers(r1)).length;
    await clickOn(`${pane} [data-local-action=upload]`);
    await until("the replace question over the pane's upload", () =>
      exists(question(r1)),
    );
    const paneAsked = await evaluate(
      `[...document.querySelectorAll(${json(`${question(r1)} [data-files-replace-name]`)})].map((e) => e.dataset.filesReplaceName)`,
    );
    if (json(paneAsked) !== json(["up1.cfg"]))
      fail(`the pane's upload asks over ${json(paneAsked)}`);
    await clickOn(`${question(r1)} [data-files-transfer-action=cancel]`);
    await sleep(300);
    if (
      readFileSync(remote("xfer/up1.cfg"), "utf8") !== "hostname up1 changed\n"
    )
      fail("Cancel replaced up1.cfg from the pane");
    if ((await transfers(r1)).length !== count)
      fail("Cancel started the pane's upload");
    await clickOn(`${pane} [data-local-action=upload]`);
    await until("the replace question again", () => exists(question(r1)));
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await ended(r1, count, "done");
    if (readFileSync(remote("xfer/up1.cfg"), "utf8") !== "pane edit\n")
      fail("Replace did not send the pane's up1.cfg");
    await clickOn(`${pane} [data-local-select="up1.cfg"]`);

    // Down: the device's ticked file goes into the pane's folder, with no
    // folder asked for.
    const paneDown = join(userData, "transfers-pane-down");
    mkdirSync(paneDown, { recursive: true });
    await fillForm({ "local-path": paneDown }, `${pane} form`);
    await paneAt(paneDown);
    // Untick whatever an earlier download left ticked on the device.
    for (const each of await evaluate(
      `[...document.querySelectorAll(${json(`${tabOf(r1)} [data-files-select]:checked`)})].map((e) => e.dataset.filesSelect)`,
    ))
      await clickOn(`${tabOf(r1)} [data-files-select="${each}"]`);
    await clickOn(`${tabOf(r1)} [data-files-select="up2.cfg"]`);
    await answerDialogs([]);
    count = (await transfers(r1)).length;
    await clickOn(`${pane} [data-local-action=download]`);
    await ended(r1, count, "done");
    if (readFileSync(join(paneDown, "up2.cfg"), "utf8") !== "hostname up2\n")
      fail("the download did not go into the pane's folder");
    if ((await dialogsAsked()).length !== 0)
      fail("a download with the local pane open asked for a folder");
    await until("the pane lists the download", async () =>
      (await paneNames()).includes("up2.cfg"),
    );
    await clickOn(`${tabOf(r1)} [data-files-select="up2.cfg"]`);

    // A file sent to the name of a folder fails, and the folder stays (#524).
    mkdirSync(remote("xfer/logs"), { recursive: true });
    writeFileSync(remote("xfer/logs/today.txt"), "log\n");
    writeFileSync(join(paneDown, "logs"), "not a folder\n");
    await clickOn(`${pane} [data-local-action=refresh]`);
    await until("logs listed", async () =>
      (await paneNames()).includes("logs"),
    );
    await clickOn(`${pane} [data-local-select="logs"]`);
    count = (await transfers(r1)).length;
    await clickOn(`${pane} [data-local-action=upload]`);
    await until("the question over the name logs", () => exists(question(r1)));
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    const overFolder = await ended(r1, count, "failed");
    if (!/a folder with that name is there/.test(overFolder.text))
      fail(`the upload over a folder says ${overFolder.text}`);
    if (readFileSync(remote("xfer/logs/today.txt"), "utf8") !== "log\n")
      fail("the upload moved the folder logs away");
    rmSync(remote("xfer/logs"), { recursive: true });

    await clickOn(`${tabOf(r1)} [data-files-action=local-pane]`);
    await until("the local pane gone", async () => !(await exists(pane)));
    step(
      "the local pane lists a local folder beside the device's; its ticked files upload into the device's folder asking over a name already there; the device's selection downloads into its folder with no folder dialog; a file sent to a folder's name fails and the folder stays",
    );

    // The editor (#167): Edit opens a text file in place of the panes, Save
    // writes it back through a temporary name, a file changed on the device
    // asks first, a binary file is refused, and closing with unsaved text
    // asks (the editor's own Close and the tab's).
    const editor = `${tabOf(r1)} [data-files-editor]`;
    const editorText = `${editor} [data-files-editor-text]`;
    const editorState = () =>
      evaluate(
        `document.querySelector(${json(`${editor} [data-files-editor-state]`)})?.textContent.trim() ?? null`,
      );
    const setEditorText = (text) =>
      evaluate(
        `(() => { const a = document.querySelector(${json(editorText)}); a.value = ${json(text)}; a.dispatchEvent(new Event("input", { bubbles: true })); })()`,
      );
    const editorQuestion = `${editor} [data-files-editor-question]`;
    const editEntry = (name) =>
      `${tabOf(r1)} [data-files-entry="${name}"] [data-files-entry-action=edit]`;
    await clickOn(editEntry("up2.cfg"));
    await until("the editor text", () => exists(editorText));
    if (
      (await evaluate(`document.querySelector(${json(editorText)}).value`)) !==
      "hostname up2\n"
    )
      fail("the editor did not show the device's file");
    if (await exists(`${tabOf(r1)} [data-files-panes]`))
      fail("the panes showed beside the editor");
    await screenshot("files-editor");
    await setEditorText("hostname up2\nline two\n");
    await until("unsaved changes said", async () =>
      (await editorState())?.includes("Unsaved"),
    );
    await clickOn(`${editor} [data-files-editor-action=save]`);
    await until("saved", async () => (await editorState()) === "Saved");
    if (
      readFileSync(remote("xfer/up2.cfg"), "utf8") !==
      "hostname up2\nline two\n"
    )
      fail("Save did not write the file on the device");
    if (readdirSync(remote("xfer")).some((name) => name.includes(".part")))
      fail("Save left its temporary file behind");

    // Changed on the device meanwhile: nothing is written until Overwrite.
    await setEditorText("mine\n");
    writeFileSync(remote("xfer/up2.cfg"), "changed on the device, longer\n");
    await clickOn(`${editor} [data-files-editor-action=save]`);
    await until("the changed question", () => exists(editorQuestion));
    if (
      (await evaluate(
        `document.querySelector(${json(editorQuestion)}).dataset.filesEditorQuestion`,
      )) !== "changed"
    )
      fail("the editor's question is not the changed one");
    await until("Cancel focused", () =>
      focused(`${editorQuestion} [data-files-editor-confirm=cancel]`),
    );
    await clickOn(`${editorQuestion} [data-files-editor-confirm=cancel]`);
    if (
      readFileSync(remote("xfer/up2.cfg"), "utf8") !==
      "changed on the device, longer\n"
    )
      fail("a cancelled Save wrote the file");
    await clickOn(`${editor} [data-files-editor-action=save]`);
    await until("the changed question again", () => exists(editorQuestion));
    await clickOn(`${editorQuestion} [data-files-editor-confirm=confirm]`);
    await until("overwritten", async () => (await editorState()) === "Saved");
    if (readFileSync(remote("xfer/up2.cfg"), "utf8") !== "mine\n")
      fail("Overwrite did not write the file");

    // Unsaved text: the tab's close asks (Cancel keeps it), so does Close.
    await setEditorText("not saved\n");
    const filesTabId = await tabIdOf(tabOf(r1));
    await clickOn(`[data-tab-bar] [data-tab="${filesTabId}"] [data-tab-close]`);
    await until("the close question for unsaved text", () =>
      exists("[data-confirm-close][data-confirm-unsaved]"),
    );
    await until("Cancel focused", () => focused("[data-confirm=cancel]"));
    await clickOn("[data-confirm=cancel]");
    await until(
      "the close question gone",
      async () => !(await exists("[data-confirm-close]")),
    );
    if (!(await exists(editorText))) fail("Cancel closed the editor");
    // So does closing the main window (#167); Cancel keeps the text.
    await closeWithButton(evaluate);
    const quitText = await until("the quit question for unsaved text", () =>
      evaluate(
        `document.querySelector("[data-confirm-quit]")?.textContent ?? null`,
      ),
    );
    if (!/unsaved changes/.test(quitText))
      fail(`the quit question does not name the unsaved text: ${quitText}`);
    await mouseClick(evaluate, "[data-quit=cancel]");
    await until(
      "the quit question gone",
      async () => !(await exists("[data-confirm-quit]")),
    );
    if (!(await exists(editorText))) fail("Cancel on quit closed the editor");
    await clickOn(`${editor} [data-files-editor-action=close]`);
    await until("the discard question", () => exists(editorQuestion));
    await clickOn(`${editorQuestion} [data-files-editor-confirm=cancel]`);
    if (!(await exists(editorText)))
      fail("Cancel on Discard closed the editor");
    await clickOn(`${editor} [data-files-editor-action=close]`);
    await clickOn(`${editorQuestion} [data-files-editor-confirm=confirm]`);
    await until("the editor closed", async () => !(await exists(editor)));
    if (readFileSync(remote("xfer/up2.cfg"), "utf8") !== "mine\n")
      fail("Discard wrote the file");

    // A binary file is refused, with the reason.
    writeFileSync(
      remote("xfer/blob.bin"),
      Buffer.from([0x89, 0x50, 0, 0, 1, 2]),
    );
    await clickOn(`${tabOf(r1)} [data-files-action=refresh]`);
    await until("blob.bin listed", async () =>
      (await names(r1)).includes("blob.bin"),
    );
    await clickOn(editEntry("blob.bin"));
    const refusal = await until("the refusal", () =>
      evaluate(
        `document.querySelector(${json(`${editor} [data-files-editor-refused]`)})?.textContent ?? null`,
      ),
    );
    if (!/binary/.test(refusal)) fail(`the refusal says: ${refusal}`);
    await clickOn(`${editor} [data-files-editor-action=close]`);
    await until("the editor closed", async () => !(await exists(editor)));
    rmSync(remote("xfer/blob.bin"));
    await clickOn(`${tabOf(r1)} [data-files-action=refresh]`);
    step(
      "Edit opens a text file in an editor in place of the panes; Save writes it through a temporary name; a file changed on the device asks before Overwrite; closing with unsaved text asks (the tab's close and the editor's); a binary file is refused with the reason",
    );

    // Permissions (#167): Permissions… shows the mode the device says, as a
    // grid and as octal, with owner and group; Set permissions sends the
    // new mode and the tab says what the device holds. (The smoke server's
    // file system may not keep a mode, so what it holds is not asserted.)
    const permissions = `${tabOf(r1)} [data-files-permissions]`;
    const permissionsOctal = `${permissions} [data-files-permissions-octal]`;
    await clickOn(
      `${tabOf(r1)} [data-files-entry="up1.cfg"] [data-files-entry-action=permissions]`,
    );
    await until("the permissions dialog", () => exists(permissionsOctal));
    await until("the mode shown", async () =>
      /^[0-7]{4}$/.test(
        await evaluate(
          `document.querySelector(${json(permissionsOctal)}).value`,
        ),
      ),
    );
    if (!(await exists(`${permissions} [data-files-permissions-grid]`)))
      fail("the permissions dialog has no grid");
    const ownerLine = await evaluate(
      `document.querySelector(${json(`${permissions} [data-files-permissions-owner]`)}).textContent`,
    );
    if (!ownerLine.includes("not changed"))
      fail(`the owner line says: ${ownerLine}`);
    await evaluate(
      `(() => { const a = document.querySelector(${json(permissionsOctal)}); a.value = "0600"; a.dispatchEvent(new Event("input", { bubbles: true })); })()`,
    );
    await until("Set permissions enabled", async () =>
      evaluate(
        `!document.querySelector(${json(`${permissions} [data-files-permissions-action=apply]`)}).disabled`,
      ),
    );
    await screenshot("files-permissions");
    await clickOn(`${permissions} [data-files-permissions-action=apply]`);
    await until(
      "the permissions dialog closed",
      async () => !(await exists(permissions)),
    );
    const permissionsNotice = await until("the permissions notice", () =>
      evaluate(
        `document.querySelector(${json(`${tabOf(r1)} [data-files-notice]`)})?.textContent ?? null`,
      ),
    );
    if (!permissionsNotice.includes("up1.cfg are now"))
      fail(`the permissions notice says: ${permissionsNotice}`);
    step(
      "Permissions… on a file shows the device's mode as a grid and octal with owner and group (not changed); Set permissions sends the new mode and the tab says what the device holds",
    );

    // Keep file times (#167, on): an upload gives the file on the device
    // its local modification time, and a download gives the local file the
    // device's.
    if (
      !(await evaluate(
        `document.querySelector(${json(`${tabOf(r1)} [data-files-keep-times]`)}).checked`,
      ))
    )
      fail("Keep file times is not on as the tab opens");
    const timedSeconds = Math.floor(Date.UTC(2021, 2, 4, 5, 6, 7) / 1000);
    writeFileSync(localFile("timed.cfg"), "hostname timed\n");
    utimesSync(localFile("timed.cfg"), timedSeconds, timedSeconds);
    const timedBefore = (await transfers(r1)).length;
    if (!(await answerDialogs([[localFile("timed.cfg")]])))
      fail("the file dialog could not be answered");
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    await ended(r1, timedBefore, "done");
    const remoteSeconds = Math.floor(
      statSync(remote("xfer/timed.cfg")).mtimeMs / 1000,
    );
    if (remoteSeconds !== timedSeconds)
      fail(
        `the uploaded file has the time ${remoteSeconds}, not ${timedSeconds}`,
      );
    await until("timed.cfg listed", async () =>
      (await names(r1)).includes("timed.cfg"),
    );
    const timedInto = join(userData, "transfers-timed");
    mkdirSync(timedInto, { recursive: true });
    const timedRemote = timedSeconds - 86400;
    utimesSync(remote("xfer/timed.cfg"), timedRemote, timedRemote);
    await answerDialogs([timedInto]);
    await clickOn(`${tabOf(r1)} [data-files-select="timed.cfg"]`);
    await clickOn(`${tabOf(r1)} [data-files-action=download]`);
    await ended(r1, timedBefore + 1, "done");
    const localSeconds = Math.floor(
      statSync(join(timedInto, "timed.cfg")).mtimeMs / 1000,
    );
    if (localSeconds !== timedRemote)
      fail(
        `the downloaded file has the time ${localSeconds}, not ${timedRemote}`,
      );
    await clickOn(`${tabOf(r1)} [data-files-select="timed.cfg"]`);
    rmSync(remote("xfer/timed.cfg"));
    await clickOn(`${tabOf(r1)} [data-files-action=refresh]`);
    step(
      "Keep file times (on as the tab opens): an upload gives the file on the device its local modification time, and a download gives the local file the device's",
    );

    // A whole folder up and down (#165): its counts and total first, then
    // every file, and a summary at the end.
    const tree = join(localFolder, "tree");
    mkdirSync(join(tree, "sub"), { recursive: true });
    writeFileSync(join(tree, "a.txt"), "alpha\n");
    writeFileSync(join(tree, "sub", "b.txt"), "bravo bravo\n");
    const folderSummary = `${tabOf(r1)} [data-files-folder-summary=done] [data-files-folder-line]`;
    await answerDialogs([tree]);
    await clickOn(`${tabOf(r1)} [data-files-action=upload-folder]`);
    await until("the folder question", () => exists(question(r1)));
    const folderQuestion = await evaluate(
      `document.querySelector(${json(question(r1))}).textContent.replace(/\\s+/g, " ")`,
    );
    if (
      !folderQuestion.includes("2 files (18 B) in 2 folders") ||
      !folderQuestion.includes("tree")
    )
      fail(`the folder question says: ${folderQuestion}`);
    if (existsSync(remote("xfer/tree")))
      fail("the folder went before the question was answered");
    await screenshot("files-folder-question");
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await until("the folder summary", () => exists(folderSummary));
    const upSummary = await evaluate(
      `document.querySelector(${json(folderSummary)}).textContent.replace(/\\s+/g, " ").trim()`,
    );
    if (!upSummary.includes("2 files done"))
      fail(`the upload's summary says: ${upSummary}`);
    if (
      readFileSync(remote("xfer/tree/a.txt"), "utf8") !== "alpha\n" ||
      readFileSync(remote("xfer/tree/sub/b.txt"), "utf8") !== "bravo bravo\n"
    )
      fail("the folder did not arrive whole");
    await clickOn(`${tabOf(r1)} [data-files-folder-action=dismiss]`);
    const treeInto = join(userData, "transfers-folder-down");
    mkdirSync(treeInto, { recursive: true });
    await until("the folder listed", async () =>
      (await names(r1)).includes("tree"),
    );
    await answerDialogs([treeInto]);
    await clickOn(
      `${tabOf(r1)} [data-files-entry="tree"] [data-files-entry-action=download-folder]`,
    );
    await until("the download question", () => exists(question(r1)));
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await until("the download's summary", () => exists(folderSummary));
    if (
      readFileSync(join(treeInto, "tree", "sub", "b.txt"), "utf8") !==
      "bravo bravo\n"
    )
      fail("the folder did not come down whole");
    await clickOn(`${tabOf(r1)} [data-files-folder-action=dismiss]`);
    step(
      "Upload folder asks with the counts and total size first, sends every file and says how it ended; a folder's Download brings it down the same way",
    );

    // Synchronise… (#165, part 2): the differences first, the copy and the
    // deletion each with a yes of their own.
    const syncLocal = join(userData, "sync-local");
    mkdirSync(syncLocal, { recursive: true });
    writeFileSync(join(syncLocal, "a.txt"), "alpha two\n");
    writeFileSync(join(syncLocal, "new.txt"), "fresh\n");
    const syncDialog = `${tabOf(r1)} [data-files-sync]`;
    const syncText = (selector) =>
      evaluate(
        `document.querySelector(${json(`${syncDialog} ${selector}`)})?.textContent.replace(/\\s+/g, " ").trim() ?? ""`,
      );
    await clickOn(`${tabOf(r1)} [data-files-open="tree"]`);
    await listed(r1, "/xfer/tree");
    await answerDialogs([syncLocal]);
    await clickOn(`${tabOf(r1)} [data-files-action=sync]`);
    await until("the comparison", () =>
      exists(`${syncDialog} [data-files-sync-plan]`),
    );
    const syncSummary = await syncText("[data-files-sync-summary]");
    if (!syncSummary.includes("To the device: 2 files (16 B)"))
      fail(`the comparison says: ${syncSummary}`);
    if (
      !(await exists(`${syncDialog} [data-files-sync-item="new.txt"]`)) ||
      !(await exists(`${syncDialog} [data-files-sync-item="a.txt"]`))
    )
      fail("the comparison does not list the files to copy");
    if (
      readFileSync(remote("xfer/tree/a.txt"), "utf8") !== "alpha\n" ||
      existsSync(remote("xfer/tree/new.txt"))
    )
      fail("the synchronisation moved before the question was answered");
    await screenshot("files-sync-question");
    await clickOn(`${syncDialog} [data-files-sync-with-deletes]`);
    await until("what a mirror would delete", () =>
      exists(`${syncDialog} [data-files-sync-delete="sub/b.txt"]`),
    );
    if (
      await evaluate(
        `document.querySelector(${json(`${syncDialog} [data-files-sync-yes-delete]`)}).checked`,
      )
    )
      fail("the deletion's yes was ticked by itself");
    await clickOn(`${syncDialog} [data-files-sync-action=confirm]`);
    await until("the synchronisation's summary", () => exists(folderSummary));
    if (
      readFileSync(remote("xfer/tree/a.txt"), "utf8") !== "alpha two\n" ||
      readFileSync(remote("xfer/tree/new.txt"), "utf8") !== "fresh\n"
    )
      fail("the synchronisation did not copy");
    if (!existsSync(remote("xfer/tree/sub/b.txt")))
      fail("a file was deleted without its own yes");
    await clickOn(`${tabOf(r1)} [data-files-folder-action=dismiss]`);
    await answerDialogs([syncLocal]);
    await clickOn(`${tabOf(r1)} [data-files-action=sync]`);
    await until("the second comparison", () =>
      exists(`${syncDialog} [data-files-sync-plan]`),
    );
    await clickOn(`${syncDialog} [data-files-sync-with-deletes]`);
    await until("the deletions listed", () =>
      exists(`${syncDialog} [data-files-sync-yes-delete]`),
    );
    await clickOn(`${syncDialog} [data-files-sync-yes-delete]`);
    if (
      (await evaluate(
        `document.querySelector(${json(`${syncDialog} [data-files-sync-action=confirm]`)}).textContent.trim()`,
      )) !== "Copy and delete"
    )
      fail("the button does not say it deletes");
    await clickOn(`${syncDialog} [data-files-sync-action=confirm]`);
    await until("the second summary", () => exists(folderSummary));
    const deletedLine = await evaluate(
      `document.querySelector(${json(folderSummary)}).textContent.replace(/\\s+/g, " ")`,
    );
    if (!deletedLine.includes("deleted"))
      fail(`the summary does not say what was deleted: ${deletedLine}`);
    if (existsSync(remote("xfer/tree/sub/b.txt")))
      fail("the file was not deleted after its yes");
    await clickOn(`${tabOf(r1)} [data-files-folder-action=dismiss]`);
    // #359: a device file dated 1990 is a clock never set: Both ways warns
    // above the lists and the copy waits for a yes of its own.
    const unsetClock = 631152000;
    utimesSync(remote("xfer/tree/a.txt"), unsetClock, unsetClock);
    await answerDialogs([syncLocal]);
    await clickOn(`${tabOf(r1)} [data-files-action=sync]`);
    await until("the third comparison", () =>
      exists(`${syncDialog} [data-files-sync-plan]`),
    );
    await clickOn(`${syncDialog} [data-files-sync-mode=both]`);
    await until("the warning about the clocks", () =>
      exists(`${syncDialog} [data-files-sync-clock-warning]`),
    );
    const clockWarning = await syncText("[data-files-sync-clock-warning]");
    if (!clockWarning.includes("before 2000"))
      fail(`the warning about the clocks says: ${clockWarning}`);
    const confirmDisabled = () =>
      evaluate(
        `document.querySelector(${json(`${syncDialog} [data-files-sync-action=confirm]`)}).disabled`,
      );
    if (!(await confirmDisabled()))
      fail("Both ways with a wrong clock can start without its own yes");
    await screenshot("files-sync-clock-warning");
    await clickOn(`${syncDialog} [data-files-sync-yes-clocks]`);
    await until(
      "the copy allowed after the yes",
      async () => !(await confirmDisabled()),
    );
    await clickOn(`${syncDialog} [data-files-sync-action=cancel]`);
    await until("the dialog closed", async () => !(await exists(syncDialog)));
    await clickOn(`${tabOf(r1)} [data-files-action=up]`);
    await listed(r1, "/xfer");
    step(
      "Synchronise… compares a folder by size and time, lists what would be copied and deleted before anything moves, copies on its yes and deletes only on a yes of its own; Both ways with a device clock before 2000 warns and waits for its own yes",
    );

    // Production: an upload asks first, Cancel focused.
    await openFiles(prod);
    await listed(prod, "/xfer");
    await answerDialogs([[localFile("up3.cfg")]]);
    await clickOn(`${tabOf(prod)} [data-files-action=upload]`);
    await until("the production question", () =>
      exists(`${question(prod)}[data-environment=production]`),
    );
    await until("Cancel focused", () =>
      focused(`${question(prod)} [data-files-transfer-action=cancel]`),
    );
    await screenshot("files-production-upload");
    await clickOn(`${question(prod)} [data-files-transfer-action=cancel]`);
    await sleep(300);
    if (existsSync(remote("xfer/up3.cfg"))) fail("Cancel uploaded up3.cfg");
    await answerDialogs([[localFile("up3.cfg")]]);
    await clickOn(`${tabOf(prod)} [data-files-action=upload]`);
    await until("the production question again", () => exists(question(prod)));
    await clickOn(`${question(prod)} [data-files-transfer-action=confirm]`);
    await ended(prod, 0, "done");
    if (!existsSync(remote("xfer/up3.cfg"))) fail("up3.cfg was not uploaded");
    await closeTabOf(evaluate, tabOf(prod));
    step(
      "an upload to a production host asks first with Cancel focused; Cancel sends nothing, the answer sends",
    );

    // A held transfer: progress and speed, the next waiting in order and
    // removed; going on while the terminal is shown. Several at once is
    // the default (#167), so the box is set to 1 for the second upload to
    // wait, and back to 3 after.
    const parallelBox = `${tabOf(r1)} [data-files-parallel]`;
    const setParallelBox = (value) =>
      evaluate(
        `(() => { const box = document.querySelector(${json(parallelBox)}); box.value = ${json(String(value))}; box.dispatchEvent(new Event("change", { bubbles: true })); })()`,
      );
    const parallelValue = () =>
      evaluate(`document.querySelector(${json(parallelBox)}).value`);
    if ((await parallelValue()) !== "3")
      fail(`the At once box shows ${await parallelValue()}, not 3`);
    await setParallelBox(1);
    await until(
      "the At once box at 1",
      async () => (await parallelValue()) === "1",
    );
    await terminal("hold sftp 1048576", "sftp held from 1048576");
    const r1Tab = await tabIdOf(tabOf(r1));
    await showTab(r1Tab);
    count = (await transfers(r1)).length;
    await answerDialogs([[localFile("big.bin"), localFile("wait.txt")]]);
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    // Held part way: the client has up to 2 MiB in flight, so where its
    // count stops varies; it stays put.
    const heldAt = async () => {
      const each = await transferAt(r1, count)();
      return each?.state === "running" && / of 8\.0 MiB/.test(each.text)
        ? each.text
        : null;
    };
    await until("big.bin held part way", async () => {
      const first = await heldAt();
      if (!first) return false;
      await sleep(1000);
      return (await heldAt()) === first;
    });
    await until("its speed shown", async () =>
      /\/s/.test(
        await evaluate(
          `document.querySelector(${json(await transferSelector(r1, count, "[data-transfer-speed]"))})?.textContent ?? ""`,
        ),
      ),
    );
    const waiting = await transferAt(r1, count + 1)();
    if (waiting?.state !== "waiting" || !/after 1/.test(waiting.text))
      fail(`wait.txt is not waiting behind big.bin: ${json(waiting)}`);
    await screenshot("files-transfers");
    await clickOn(
      await transferSelector(r1, count + 1, "[data-transfer-action=cancel]"),
    );
    await until(
      "wait.txt taken off the list",
      async () => (await transfers(r1)).length === count + 1,
    );
    if (!(await exists(`${tabOf(r1)} [data-transfer-name="big.bin"]`)))
      fail("Remove took the running transfer off the list");
    await terminal("release sftp", "sftp released");
    await ended(r1, count, "done");
    if (readFileSync(remote("xfer/big.bin")).length !== big.length)
      fail("big.bin did not arrive whole while the terminal was shown");
    await setParallelBox(3);
    await until(
      "the At once box back at 3",
      async () => (await parallelValue()) === "3",
    );
    step(
      "a running transfer shows progress and speed, the next waits in order (the At once box at 1) and Remove takes it off the list; it goes on to the end while another tab is shown",
    );

    // Two downloads on their way to one local name (#524): the second gets
    // a numbered name, and both files are there at the end.
    const twice = join(userData, "transfers-twice");
    mkdirSync(twice, { recursive: true });
    await terminal("hold sftp 1048576", "sftp held from 1048576");
    await showTab(r1Tab);
    await clickOn(`${tabOf(r1)} [data-files-select="big.bin"]`);
    count = (await transfers(r1)).length;
    for (const more of [1, 2]) {
      await answerDialogs([twice]);
      await clickOn(`${tabOf(r1)} [data-files-action=download]`);
      await until(
        `download ${more} of big.bin listed`,
        async () => (await transfers(r1)).length === count + more,
      );
    }
    const numbered = await transferAt(r1, count + 1)();
    if (!/ as big \(2\)\.bin/.test(numbered.text))
      fail(`the second download's row says ${numbered.text}`);
    await terminal("release sftp", "sftp released");
    await showTab(r1Tab);
    await ended(r1, count, "done");
    await ended(r1, count + 1, "done");
    for (const each of ["big.bin", "big (2).bin"])
      if (readFileSync(join(twice, each)).length !== big.length)
        fail(`${each} did not arrive whole`);
    await clickOn(`${tabOf(r1)} [data-files-select="big.bin"]`);
    step(
      "a second download to the same local name, while the first is on its way, is saved beside it under a numbered name",
    );

    // Cancel a running upload: its partial file is kept, and Resume goes on
    // from it after the question (#164).
    rmSync(remote("xfer/big.bin"));
    await terminal("hold sftp 1048576", "sftp held from 1048576");
    await showTab(r1Tab);
    await clickOn(`${tabOf(r1)} [data-files-action=refresh]`);
    count = (await transfers(r1)).length;
    await answerDialogs([[localFile("big.bin")]]);
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    await until(
      "big.bin running",
      async () => (await transferAt(r1, count)())?.state === "running",
    );
    await clickOn(
      await transferSelector(r1, count, "[data-transfer-action=cancel]"),
    );
    await terminal("release sftp", "sftp released");
    await showTab(r1Tab);
    const cancelled = await ended(r1, count, "cancelled");
    if (
      !/The partial file was kept as \/xfer\/\.big\.bin\.part-[0-9a-f]+: the transfer can go on from it/.test(
        cancelled.text,
      )
    )
      fail(`the cancelled upload says ${cancelled.text}`);
    if (existsSync(remote("xfer/big.bin")))
      fail("the cancelled upload is at its name before it is whole");
    const parts = readdirSync(remote("xfer")).filter((name) =>
      name.startsWith(".big.bin.part-"),
    );
    if (parts.length !== 1)
      fail(`the cancelled upload left ${json(parts)}, not one part`);
    step(
      "a cancelled upload says its partial file was kept and can be gone on from",
    );
    // The released device finishes the writes that were waiting: the part
    // is left alone once its size stops growing.
    const partOf = () => {
      const [name] = readdirSync(remote("xfer")).filter((name) =>
        name.startsWith(".big.bin.part-"),
      );
      return name ? statSync(remote(`xfer/${name}`)).size : -1;
    };
    // Settled: the part exists and three reads 200 ms apart agree.
    const sizes = [];
    await until("the part's size settled", async () => {
      sizes.push(partOf());
      await sleep(200);
      const [a, b, c] = sizes.slice(-3);
      return sizes.length >= 3 && a > 0 && a === b && b === c;
    });
    await clickOn(
      await transferSelector(r1, count, "[data-transfer-action=resume]"),
    );
    await until("the resume question", () => exists(question(r1)));
    const resumeText = await evaluate(
      `document.querySelector(${json(`${question(r1)} [data-files-transfer-detail]`)})?.textContent ?? ""`,
    );
    if (!/already there were checked/.test(resumeText))
      fail(`the resume question says ${resumeText}`);
    await clickOn(`${question(r1)} [data-files-transfer-action=confirm]`);
    await ended(r1, count + 1, "done");
    if (readFileSync(remote("xfer/big.bin")).compare(big) !== 0)
      fail("the resumed upload is not the file");
    if (readdirSync(remote("xfer")).some((name) => name.startsWith(".big.bin")))
      fail("the resumed upload left its part behind");
    if (await exists(`${tabOf(r1)} [data-transfer-action=resume]`))
      fail("the resumed row still offers Resume");
    rmSync(remote("xfer/big.bin"));
    step(
      "Resume asks after comparing the part, goes on from it and ends with the whole file in place",
    );

    // Closing the tab and the main window while a transfer runs asks
    // first; Cancel keeps everything.
    await terminal("hold sftp 1048576", "sftp held from 1048576");
    await showTab(r1Tab);
    count = (await transfers(r1)).length;
    await answerDialogs([[localFile("big.bin")]]);
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    await until(
      "big.bin running",
      async () => (await transferAt(r1, count)())?.state === "running",
    );
    await clickOn(`[data-tab-bar] [data-tab="${r1Tab}"] [data-tab-close]`);
    await until("the close question", () =>
      exists("[data-confirm-close][data-confirm-transfers='1']"),
    );
    await until("Cancel focused", () => focused("[data-confirm=cancel]"));
    await clickOn("[data-confirm=cancel]");
    await until(
      "the close question gone",
      async () => !(await exists("[data-confirm-close]")),
    );
    if ((await transferAt(r1, count)())?.state !== "running")
      fail("Cancel on the close question stopped the transfer");
    await closeWithButton(evaluate);
    const quit = await until("the quit question", () =>
      evaluate(
        `document.querySelector("[data-confirm-quit]")?.textContent ?? null`,
      ),
    );
    if (!/1 transfer is running or waiting/.test(quit))
      fail(`the quit question does not name the transfer: ${quit}`);
    await mouseClick(evaluate, "[data-quit=cancel]");
    await until(
      "the quit question gone",
      async () => !(await exists("[data-confirm-quit]")),
    );
    if ((await transferAt(r1, count)())?.state !== "running")
      fail("Cancel on the quit question stopped the transfer");
    await clickOn(`[data-tab-bar] [data-tab="${r1Tab}"] [data-tab-close]`);
    await until("the close question again", () =>
      exists("[data-confirm-close][data-confirm-transfers]"),
    );
    await clickOn("[data-confirm=close]");
    await until("the Files tab closed", async () => !(await exists(tabOf(r1))));
    await terminal("release sftp", "sftp released");
    await until(
      "the cancelled upload's file removed",
      async () => !existsSync(remote("xfer/big.bin")),
    );
    // Its connection goes once the file is removed: asked until it has.
    await until("no SFTP connection left", async () => {
      await terminal("show sftp", "sftp connections: ");
      const said = [...(await screen()).matchAll(/sftp connections: (\d+)/g)];
      return said.at(-1)?.[1] === "0";
    });
    step(
      "closing a Files tab or the main window while a transfer runs asks first (the app's question names it); Cancel keeps it running, Close tab cancels it",
    );

    // A cancelled upload's kept part goes with the tab: closing the tab
    // removes it from the device.
    await openFiles(r1);
    await listed(r1, "/xfer");
    await terminal("hold sftp 1048576", "sftp held from 1048576");
    await showTab(await tabIdOf(tabOf(r1)));
    count = (await transfers(r1)).length;
    await answerDialogs([[localFile("big.bin")]]);
    await clickOn(`${tabOf(r1)} [data-files-action=upload]`);
    await until(
      "big.bin running",
      async () => (await transferAt(r1, count)())?.state === "running",
    );
    await clickOn(
      await transferSelector(r1, count, "[data-transfer-action=cancel]"),
    );
    await terminal("release sftp", "sftp released");
    await showTab(await tabIdOf(tabOf(r1)));
    await ended(r1, count, "cancelled");
    const keptParts = () =>
      readdirSync(remote("xfer")).filter((name) =>
        name.startsWith(".big.bin.part-"),
      );
    if (keptParts().length !== 1)
      fail(`the cancelled upload left ${json(keptParts())}, not one part`);
    await clickOn(
      `[data-tab-bar] [data-tab="${await tabIdOf(tabOf(r1))}"] [data-tab-close]`,
    );
    await until("the Files tab closed", async () => !(await exists(tabOf(r1))));
    await until(
      "the kept part removed from the device",
      async () => keptParts().length === 0,
    );
    step(
      "closing the Files tab removes the part a cancelled upload kept (no .big.bin.part-* is left on the device)",
    );

    // SCP only: the form in place of the listing.
    await openFiles(scp);
    await until("the SCP host's key asked", () =>
      exists(`${tabOf(scp)} [data-decision=trustAndRemember]:not(:disabled)`),
    );
    await clickOn(`${tabOf(scp)} [data-decision=trustAndRemember]`);
    await until(
      "the SCP form",
      async () => (await filesState(scp)) === "transfer-only",
    );
    const status = await evaluate(
      `document.querySelector(${json(`${tabOf(scp)} [data-files-status]`)})?.textContent ?? ""`,
    );
    if (!/No connection held/.test(status))
      fail(`the SCP tab's status says ${status}`);
    if (!(await exists(`${tabOf(scp)} [data-files-replaced]`)))
      fail("the SCP form does not say an existing file is replaced");
    if (await exists(`${tabOf(scp)} [data-files-folder]`))
      fail("the SCP tab shows a listing");
    const field = (name) =>
      evaluate(
        `document.querySelector(${json(`${tabOf(scp)} [name=${name}]`)})?.value ?? null`,
      );
    // Before a file is chosen the path is the platform's file folder.
    if ((await field("files-send-remote")) !== "/scp/")
      fail(
        `the send's path starts as ${json(await field("files-send-remote"))}, not the platform's file folder`,
      );
    if (
      !(await evaluate(
        `document.querySelector(${json(`${tabOf(scp)} [data-files-action=send]`)}).disabled`,
      ))
    )
      fail("Send is offered before a file is chosen");
    await answerDialogs([localFile("up1.cfg")]);
    await clickOn(`${tabOf(scp)} [data-files-action=choose-send]`);
    await until(
      "the path filled in",
      async () => (await field("files-send-remote")) === "/scp/up1.cfg",
    );
    await screenshot("files-scp");
    await clickOn(`${tabOf(scp)} [data-files-action=send]`);
    const sent = await ended(scp, 0, "done");
    if (!sent.text.includes("could not be checked"))
      fail(`the SCP upload says ${sent.text}`);
    if (
      readFileSync(join(scpFolder, "scp/up1.cfg"), "utf8") !==
      "hostname up1 changed\n"
    )
      fail("the SCP send did not reach the device");
    await drop(`${tabOf(scp)} [data-files-send]`, [localFile("up2.cfg")]);
    await until(
      "the dropped file in the form",
      async () => (await field("files-send-local")) === localFile("up2.cfg"),
    );
    if ((await field("files-send-remote")) !== "/scp/up2.cfg")
      fail("the dropped file's path was not filled in");
    await fillForm(
      { "files-fetch-remote": "/scp/up1.cfg", "files-fetch-local": fetched },
      `${tabOf(scp)} [data-files-fetch]`,
    );
    await ended(scp, 1, "done");
    if (
      readFileSync(join(fetched, "up1.cfg"), "utf8") !==
      "hostname up1 changed\n"
    )
      fail("the SCP fetch did not arrive");
    step(
      "a device with SCP only shows the form, says no connection is held and that an existing file is replaced; it sends a chosen or dropped file to the path filled in and fetches a typed path",
    );

    // A refusal in the device's words, the hint under it.
    await doubleClick(row(scp));
    await until("xfer-scp's terminal", async () =>
      (await screen()).includes("test-ssh$"),
    );
    const scpTerminal = await tabIdOf(SHOWN_SESSION);
    await type("scp off\r");
    await until("scp off", async () => (await screen()).includes("scp off"));
    await showTab(await tabIdOf(tabOf(scp)));
    await clickOn(`${tabOf(scp)} [data-files-action=send]`);
    await ended(scp, 2, "failed");
    const reasonText = await evaluate(
      `document.querySelector(${json(await transferSelector(scp, 2, "[data-transfer-reason]"))})?.textContent ?? ""`,
    );
    const hintText = await evaluate(
      `document.querySelector(${json(await transferSelector(scp, 2, "[data-transfer-hint]"))})?.textContent ?? ""`,
    );
    if (!reasonText.includes("Administratively disabled"))
      fail(`the refusal says ${reasonText}`);
    if (!hintText.includes("ip scp server enable"))
      fail(`the refusal's hint says ${hintText}`);
    const resumeNote = await evaluate(
      `document.querySelector(${json(await transferSelector(scp, 2, "[data-transfer-resume-note]"))})?.textContent ?? ""`,
    );
    if (!resumeNote.includes("SCP cannot resume"))
      fail(`the failed SCP send's resume note says ${resumeNote}`);
    if (await exists(`${tabOf(scp)} [data-transfer-action=resume]`))
      fail("an SCP transfer offers Resume");
    await screenshot("files-scp-refused");
    await showTab(scpTerminal);
    await type("scp on\r");
    await until("scp on", async () => (await screen()).includes("scp on"));
    step(
      "a device's refusal shows in its own words with the hint under it, and a failed SCP send says SCP cannot resume",
    );

    // SCP only, with a login that asks a one-time code each time (#109):
    // each transfer's own login asks it over the SCP form; the password
    // typed for the tab is not asked again; Cancel fails that transfer
    // alone and the next asks for itself. The device's key was remembered
    // above, so only the code is asked.
    writeFileSync(
      otpFile,
      `address: 127.0.0.1\nport: ${SCP_PORT}\nplatform: smoke-scp\n`,
    );
    await until("the one-time-code host in the tree", () => exists(row(otp)));
    await openFiles(otp);
    const typedLogin = `${tabOf(otp)} [data-files-login] [data-login-prompt]`;
    await until("the login asked over the tab", () => exists(typedLogin));
    await evaluate(`(() => {
      const form = document.querySelector(${json(typedLogin)});
      for (const [name, value] of [["answer-0", ${json(OTP_USERNAME)}], ["answer-1", ${json(PASSWORD)}]]) {
        const input = form.querySelector("[name=" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    })()`);
    await clickOn(`${typedLogin} button[type=submit]`);
    const codePrompt = `${tabOf(otp)} [data-login-prompt]`;
    /** Waits for the code's question over the tab: one field, the code. */
    const codeAsked = async (what) => {
      await until(`the code asked for ${what}`, async () =>
        (
          await evaluate(
            `document.querySelector(${json(codePrompt)})?.textContent ?? ""`,
          )
        ).includes("Verification code:"),
      );
      if (await exists(`${codePrompt} [name=answer-1]`))
        fail(`${what} asks more than the code`);
    };
    const answerCode = async () => {
      await until("the code's field focused", () =>
        evaluate(
          `document.activeElement === document.querySelector(${json(`${codePrompt} input[name=answer-0]`)})`,
        ),
      );
      await type(ONE_TIME_CODE);
      await clickOn(`${codePrompt} button[type=submit]`);
      await until(
        "the code's question gone",
        async () => !(await exists(codePrompt)),
      );
    };
    await codeAsked("the tab's login");
    await answerCode();
    // A login that ended in a failure says so at once, with its reason; a
    // wait that times out says what the tab was doing. It lasts twice the
    // connection's own limit (15 s): at one limit, a login that stalled
    // and ended in the core's own timeout could not be told from a slow one.
    await until(
      "the one-time-code host's SCP form",
      async () => {
        const state = await filesState(otp);
        if (state === "transfer-only") return true;
        if (state === "failed" || state === "lost")
          fail(
            `the one-time-code host's tab is ${state}: ${await evaluate(
              `document.querySelector(${json(`${tabOf(otp)} [data-files-reason]`)})?.textContent ?? ""`,
            )}`,
          );
        const asking = await exists(`${tabOf(otp)} [data-login-prompt]`);
        throw new Error(
          `the tab is ${state}${asking ? ", a question is shown" : ""}`,
        );
      },
      2 * TIMEOUT_MS,
    );
    const otpField = (name) =>
      evaluate(
        `document.querySelector(${json(`${tabOf(otp)} [name=${name}]`)})?.value ?? null`,
      );
    rmSync(join(scpFolder, "scp/up3.cfg"), { force: true });
    await answerDialogs([localFile("up3.cfg")]);
    await clickOn(`${tabOf(otp)} [data-files-action=choose-send]`);
    await until(
      "the one-time-code host's path filled in",
      async () => (await otpField("files-send-remote")) === "/scp/up3.cfg",
    );
    await clickOn(`${tabOf(otp)} [data-files-action=send]`);
    await codeAsked("the send's login");
    // The row follows the transfer at most every 200 ms: it may still
    // read Waiting when the question appears.
    await until(
      "the send asking its code shown as connecting",
      async () => (await transferAt(otp, 0)())?.state === "connecting",
    );
    if ((await filesState(otp)) !== "transfer-only")
      fail("the send's question is not over the SCP form");
    await screenshot("files-scp-code");
    await clickOn(`${codePrompt} .actions button[type=button]`);
    const declined = await ended(otp, 0, "failed");
    if (!declined.text.includes("the login was cancelled"))
      fail(`the cancelled send says ${declined.text}`);
    if (await exists(codePrompt)) fail("the cancelled question stayed");
    if (existsSync(join(scpFolder, "scp/up3.cfg")))
      fail("a send whose login was cancelled reached the device");
    await clickOn(`${tabOf(otp)} [data-files-action=send]`);
    await codeAsked("the next send's login");
    await answerCode();
    await ended(otp, 1, "done");
    if (
      readFileSync(join(scpFolder, "scp/up3.cfg"), "utf8") !== "hostname up3\n"
    )
      fail("the send whose code was answered did not reach the device");
    step(
      "on a device with SCP only, each send's login asks its one-time code over the form (the typed password is not asked again); Cancel fails that send alone, the next asks again and goes through once answered",
    );
    await closeTabOf(evaluate, tabOf(otp));

    await closeTabOf(evaluate, tabOf(scp));
    for (const tab of [scpTerminal, terminalTab]) {
      await clickOn(`[data-tab-bar] [data-tab="${tab}"] [data-tab-close]`);
      await until("the close question", () => exists("[data-confirm=close]"));
      await clickOn("[data-confirm=close]");
      await until(
        "the session's tab closed",
        async () => !(await exists(`.slot[data-tab="${tab}"]`)),
      );
    }
  } finally {
    // The dialogs answer for themselves again.
    await evaluate(`(() => {
      if (window.__smokeFetch) {
        window.fetch = window.__smokeFetch;
        delete window.__smokeFetch;
      }
    })()`).catch(() => {});
    if (savedKnownHosts === null) rmSync(knownHosts, { force: true });
    else writeFileSync(knownHosts, savedKnownHosts);
    if (savedPlatforms === null) rmSync(platformsFile, { force: true });
    else writeFileSync(platformsFile, savedPlatforms);
    rmSync(folder, { recursive: true, force: true });
    rmSync(otpFile, { force: true });
  }
}

/**
 * The file job (#107), after `fileTransfers` (the `files-login` profile,
 * the example server's key trusted): a file sent from a folder's panel to
 * its two hosts over SFTP (a telnet one skipped, the production one
 * confirmed), checked on disk; its kept run opened with the file's name,
 * size and hashes, refused as a saved job; run again, both hosts already
 * there.
 */
export async function fileJob({ evaluate, fillForm, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const folder = join(workspace, "Staging");
  const platformsFile = join(workspace, "_platforms.yaml");
  const savedPlatforms = existsSync(platformsFile)
    ? readFileSync(platformsFile, "utf8")
    : null;
  const localFolder = join(userData, "stage-local");
  const localFile = join(localFolder, "stage.bin");
  // Each host has a folder of its own on the one example server: two
  // hosts sending to one path would be two devices sharing a file, and
  // the second would find the first's half-written file there.
  const remote = (name, folder = "stage") => join(sftpFolder, folder, name);
  const hash = (kind) =>
    createHash(kind).update(readFileSync(localFile)).digest("hex");
  const atStep = (name) => exists(`${JOB_TAB}[data-step=${name}]`);
  const r1 = "Staging/stage-r1.yaml";
  const prod = "Staging/stage-prod.yaml";
  const telnet = "Staging/stage-telnet.yaml";
  const results = () =>
    evaluate(`Object.fromEntries([...document.querySelectorAll(${json(`${JOB_TAB} [data-job-result]`)})].map(
      (r) => [r.dataset.jobResult, { state: r.dataset.hostState, reason: r.querySelector("[data-job-reason]")?.textContent ?? "" }]))`);
  const finished = () =>
    until("the file job finished", () =>
      exists(`${JOB_TAB} [data-job-progress][data-finished]`),
    );
  const confirmAndStart = async () => {
    await clickOn(`${JOB_TAB} [name=job-confirm-production]`);
    await until("the start button enabled", () =>
      evaluate(
        `!document.querySelector(${json(`${JOB_TAB} [data-job=start]`)}).disabled`,
      ),
    );
    await clickOn(`${JOB_TAB} [data-job=start]`);
  };

  rmSync(localFolder, { recursive: true, force: true });
  mkdirSync(localFolder, { recursive: true });
  const bytes = Buffer.alloc(3 * 1024 * 1024);
  for (let i = 0; i < bytes.length; i += 1024) bytes[i] = i % 253;
  writeFileSync(localFile, bytes);
  for (const each of ["stage", "stage-prod"]) {
    rmSync(join(sftpFolder, each), { recursive: true, force: true });
    mkdirSync(join(sftpFolder, each), { recursive: true });
  }

  try {
    writeFileSync(
      platformsFile,
      `${savedPlatforms ?? ""}smoke-stage:\n  prompt: 'test-ssh\\$ '\n  file_folder: /stage\nsmoke-stage-prod:\n  prompt: 'test-ssh\\$ '\n  file_folder: /stage-prod\n`,
    );
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "_folder.yaml"),
      `credential_profile: files-login\nport: ${SSH_PORT}\nplatform: smoke-stage\n`,
    );
    writeFileSync(join(folder, "stage-r1.yaml"), "address: 127.0.0.1\n");
    writeFileSync(
      join(folder, "stage-prod.yaml"),
      "address: 127.0.0.1\nenvironment: production\nplatform: smoke-stage-prod\n",
    );
    writeFileSync(
      join(folder, "stage-telnet.yaml"),
      "address: 127.0.0.1\nprotocol: telnet\n",
    );
    const folderRow = 'nav button[data-item=folder][data-path="Staging"]';
    await until("the Staging folder in the tree", () => exists(folderRow));
    // Written on disk, so their stored logins wait for a yes (#343).
    await sendWaitingLogins(evaluate, "the Staging hosts");

    // From the folder's panel, a third kind beside snippet and script.
    await clickOn(folderRow);
    await showDetails(evaluate);
    await until("the Staging folder's side panel", () =>
      exists(".side [data-folder-send-file]"),
    );
    await clickOn(".side [data-folder-send-file]");
    await until("the send-file tab", () => atStep("file"));
    await fillForm({ "job-file": localFile }, `${JOB_TAB} form`);
    await until("the pre-flight list", () => atStep("preflight"));
    const plan = await evaluate(`(() => {
      const d = document.querySelector(${json(JOB_TAB)});
      return {
        name: d.querySelector("[data-job-file-name]")?.textContent ?? "",
        size: d.querySelector("[data-job-file-size]")?.dataset.jobFileSize ?? "",
        runs: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost),
        destinations: [...d.querySelectorAll("[data-job-host] [data-job-destination]")].map((c) => c.dataset.jobDestination),
        skipped: Object.fromEntries([...d.querySelectorAll("[data-job-skipped]")].map(
          (r) => [r.dataset.jobSkipped, r.dataset.skipReason])),
        production: d.querySelector("[data-job-production-names]")?.textContent ?? "",
        parallel: d.querySelector("[name=job-parallel]")?.value ?? "",
        startDisabled: d.querySelector("[data-job=start]").disabled,
      };
    })()`);
    if (plan.name !== "stage.bin" || plan.size !== String(bytes.length))
      fail(`pre-flight shows the file as ${plan.name} of ${plan.size} bytes`);
    if (json(plan.runs) !== json([prod, r1]))
      fail(`the file job would send to ${json(plan.runs)}`);
    if (
      json(plan.destinations) !==
      json(["/stage-prod/stage.bin", "/stage/stage.bin"])
    )
      fail(`the destinations are ${json(plan.destinations)}`);
    if (json(plan.skipped) !== json({ [telnet]: "notSsh" }))
      fail(`the file job skips ${json(plan.skipped)}`);
    if (plan.production !== "stage-prod" || !plan.startDisabled)
      fail(`the production host must be confirmed first: ${json(plan)}`);
    if (plan.parallel !== "3")
      fail(`hosts at once starts at ${plan.parallel}, not 3`);
    if (await exists(`${JOB_TAB} [data-save-job=open]:not(:disabled)`))
      fail("a file job can be saved as a job");
    await screenshot("file-job-preflight");
    step(
      "Send file… on a folder plans the file's name and size, each host's platform file folder, skips the telnet host, asks for production once and starts at 3 hosts at once",
    );

    // The file folders come from the workspace's own definitions, not
    // approved on this computer: pre-flight lists each, warns on its host,
    // and Start stays unavailable even with production confirmed (#89).
    await clickOn(`${JOB_TAB} [name=job-confirm-production]`);
    const blocked = await evaluate(`(() => {
      const d = document.querySelector(${json(JOB_TAB)});
      return {
        listed: [...d.querySelectorAll("[data-job-unapproved-platform]")].map((b) => b.dataset.jobUnapprovedPlatform),
        warned: [...d.querySelectorAll("[data-job-host]")].filter((r) => r.querySelector("[data-job-platform-warning]")).map((r) => r.dataset.jobHost),
        confirmed: d.querySelector("[name=job-confirm-production]").checked,
        startDisabled: d.querySelector("[data-job=start]").disabled,
      };
    })()`);
    if (
      json(blocked.listed) !== json(["smoke-stage-prod", "smoke-stage"]) ||
      json(blocked.warned) !== json([prod, r1]) ||
      !blocked.confirmed ||
      !blocked.startDisabled
    )
      fail(
        `pre-flight must stop the job until its definitions are approved: ${json(blocked)}`,
      );
    await screenshot("file-job-unapproved");
    for (const name of blocked.listed) {
      const box = `${JOB_TAB} [data-job-unapproved-platform=${json(name)}]`;
      await clickOn(`${box} [data-platform-approve]`);
      await until(`${name} approved`, async () => !(await exists(box)));
    }
    if (await exists(`${JOB_TAB} [data-job-platform-warning]`))
      fail("a host still carries the definition's warning once approved");
    step(
      "the workspace's definitions whose file folders the job sends to stop it in pre-flight (Start unavailable, each host warned); approving each on this computer clears them",
    );

    await confirmAndStart();
    await finished();
    const sent = await results();
    for (const host of [r1, prod]) {
      if (sent[host]?.state !== "done")
        fail(`${host} ended ${json(sent[host])}`);
    }
    for (const each of ["stage", "stage-prod"]) {
      if (!readFileSync(remote("stage.bin", each)).equals(bytes))
        fail(`the file did not reach /${each} byte for byte`);
    }
    await screenshot("file-job-sent");
    step("the file job sends the file to each host, each ends Sent");

    // The kept run: the file, its hashes, the destination; not saveable.
    await clickOn(`${JOB_TAB} [data-job=view]`);
    await until("the file run's tab", () =>
      exists(`${RUN_TAB} [data-run-file-md5]`),
    );
    const kept = await evaluate(`(() => {
      const d = document.querySelector(${json(RUN_TAB)});
      return {
        file: d.querySelector("[data-run-file]")?.dataset.runFile ?? "",
        md5: d.querySelector("[data-run-file-md5]")?.textContent.trim() ?? "",
        sha256: d.querySelector("[data-run-file-sha256]")?.textContent.trim() ?? "",
        destination: d.querySelector("[data-run-file-destination]")?.textContent.trim() ?? "",
        overwrite: d.querySelector("[data-run-file-overwrite]")?.dataset.runFileOverwrite ?? "",
        hosts: Object.fromEntries([...d.querySelectorAll("[data-run-host]")].map(
          (r) => [r.dataset.runHost, { state: r.dataset.hostState, bytes: r.querySelector("[data-run-bytes]")?.dataset.runBytes ?? "" }])),
        saveable: !!d.querySelector("[data-save-job=open]:not(:disabled)"),
        saveTitle: d.querySelector("[data-save-job=open]")?.title ?? "",
      };
    })()`);
    if (kept.file !== "stage.bin") fail(`the run keeps the file ${kept.file}`);
    if (kept.md5 !== hash("md5") || kept.sha256 !== hash("sha256"))
      fail(`the run's hashes are not the file's: ${json(kept)}`);
    if (
      !kept.destination.includes("platform file folder") ||
      kept.overwrite !== "no"
    )
      fail(`the run keeps the destination as ${json(kept)}`);
    for (const host of [r1, prod]) {
      const entry = kept.hosts[host];
      if (entry?.state !== "done" || entry.bytes !== String(bytes.length))
        fail(`the run keeps ${host} as ${json(entry)}`);
    }
    if (kept.saveable || !kept.saveTitle.includes("cannot be saved"))
      fail(`the file run can be saved as a job: ${json(kept)}`);
    await screenshot("file-job-run");
    step(
      "its kept run shows the file's name, size, MD5 and SHA-256, the destination and each host's bytes; saving it as a job is refused with the reason",
    );

    // Opened later from the Jobs view, read back from disk.
    const runId = await evaluate(
      `document.querySelector(${json(RUN_TAB)})?.dataset.runTab ?? ""`,
    );
    await closeTabOf(evaluate, RUN_TAB);
    await until("the run tab closed", async () => !(await exists(RUN_TAB)));
    await openRun(evaluate, runId);
    await until("the reopened run's hashes", () =>
      exists(`${RUN_TAB} [data-run-file-md5]`),
    );
    const reopened = await evaluate(
      `document.querySelector(${json(`${RUN_TAB} [data-run-file-sha256]`)})?.textContent.trim() ?? ""`,
    );
    if (reopened !== hash("sha256"))
      fail(`the reopened run's SHA-256 is ${reopened}`);
    step("the kept run opened later from the Jobs view shows the same file");

    // Run again without overwrite: the file is already there.
    await clickOn(`${RUN_TAB} [data-run-action=again]`);
    await until("run again's pre-flight", () => atStep("preflight"));
    await confirmAndStart();
    await finished();
    const again = await results();
    for (const host of [r1, prod]) {
      if (again[host]?.state !== "alreadyThere")
        fail(`run again left ${host} ${json(again[host])}`);
    }
    step("run again without overwrite counts each host as already there");
    await clickOn(`${JOB_TAB} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(JOB_TAB)));
    await closeTabOf(evaluate, RUN_TAB);

    // Two hosts selected with Ctrl held (#110): Send file… from the menu
    // reaches pre-flight with exactly those two, in the tree's order.
    const hostRow = (id) => `nav button[data-host=${json(id)}]`;
    await expandFolder(evaluate, folderRow);
    await clickOn(hostRow(r1));
    await mouseClick(evaluate, hostRow(prod), { modifiers: CTRL });
    await until("two Staging hosts selected", () =>
      exists("[data-selection='2']"),
    );
    await mouseClick(evaluate, hostRow(r1), { button: "right" });
    await until("the selection's menu", () =>
      exists("[role=menu][data-menu-hosts='2'] [data-menu=send-file]"),
    );
    await clickOn("[role=menu] [data-menu=send-file]");
    await until("the send-file tab on the selection", () => atStep("file"));
    const tabs = await evaluate(
      `[...document.querySelectorAll("[data-tab-view=job]")].map((t) => t.textContent.trim()).join(" | ")`,
    );
    if (!tabs.includes("Send file to 2 hosts"))
      fail(`the job tab is called ${json(tabs)}`);
    await fillForm({ "job-file": localFile }, `${JOB_TAB} form`);
    await until("the selection's pre-flight", () => atStep("preflight"));
    const chosen = await evaluate(`(() => {
      const d = document.querySelector(${json(JOB_TAB)});
      return {
        runs: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost),
        skipped: [...d.querySelectorAll("[data-job-skipped]")].map((r) => r.dataset.jobSkipped),
      };
    })()`);
    if (json(chosen) !== json({ runs: [prod, r1], skipped: [] }))
      fail(`the file job on the selection plans ${json(chosen)}`);
    await screenshot("file-job-selection");
    step(
      "Send file… on two hosts selected with Ctrl+click reached pre-flight with exactly those two, in the tree's order",
    );
    await clickOn(`${JOB_TAB} [data-job=dismiss]`);
    await until("the job tab closed", async () => !(await exists(JOB_TAB)));
    await clickOn("[data-selection-clear]");

    // The fetch job (#165), a fourth file kind: the file each host sent
    // above, fetched back into a folder of this computer, one folder per
    // host, and again into numbered names.
    const fetchedInto = join(localFolder, "fetched");
    const landed = (host, name) => join(fetchedInto, host, name);
    await clickOn(folderRow);
    await showDetails(evaluate);
    await until("the Staging folder's Fetch file button", () =>
      exists(".side [data-folder-fetch-file]"),
    );
    await clickOn(".side [data-folder-fetch-file]");
    await until("the fetch tab", () => atStep("file"));
    if (!(await exists(`${JOB_TAB} [data-job-fetch-form]`)))
      fail("Fetch file… opened the send form");
    await fillForm(
      { "job-fetch-path": "/stage/stage.bin", "job-fetch-folder": fetchedInto },
      `${JOB_TAB} form`,
    );
    await until("the fetch pre-flight", () => atStep("preflight"));
    const fetchPlan = await evaluate(`(() => {
      const d = document.querySelector(${json(JOB_TAB)});
      return {
        runs: [...d.querySelectorAll("[data-job-host]")].map((r) => r.dataset.jobHost),
        details: Object.fromEntries([...d.querySelectorAll("[data-job-host]")].map(
          (r) => [r.dataset.jobHost, r.querySelector(".details")?.textContent ?? ""])),
        skipped: Object.fromEntries([...d.querySelectorAll("[data-job-skipped]")].map(
          (r) => [r.dataset.jobSkipped, r.dataset.skipReason])),
        production: d.querySelector("[data-job-production-names]")?.textContent ?? "",
        parallel: d.querySelector("[name=job-parallel]")?.value ?? "",
        startDisabled: d.querySelector("[data-job=start]").disabled,
      };
    })()`);
    if (json(fetchPlan.runs) !== json([prod, r1]))
      fail(`the fetch job would fetch from ${json(fetchPlan.runs)}`);
    for (const [host, name] of [
      [prod, "stage-prod"],
      [r1, "stage-r1"],
    ]) {
      const text = fetchPlan.details[host];
      if (
        !text.includes("From /stage/stage.bin") ||
        !text.includes(`Into ${join(fetchedInto, name)}`)
      )
        fail(`pre-flight shows ${host} as ${json(text)}`);
    }
    if (json(fetchPlan.skipped) !== json({ [telnet]: "notSsh" }))
      fail(`the fetch job skips ${json(fetchPlan.skipped)}`);
    if (
      fetchPlan.production !== "stage-prod" ||
      !fetchPlan.startDisabled ||
      fetchPlan.parallel !== "3"
    )
      fail(`the fetch pre-flight is ${json(fetchPlan)}`);
    if (existsSync(fetchedInto)) fail("pre-flight made the folder");
    await screenshot("fetch-job-preflight");
    step(
      "Fetch file… on a folder plans each host's source and its own folder, skips the telnet host, asks for production once and starts at 3 hosts at once; pre-flight writes nothing",
    );

    await confirmAndStart();
    await finished();
    const got = await results();
    for (const host of [r1, prod]) {
      if (got[host]?.state !== "done") fail(`${host} ended ${json(got[host])}`);
    }
    for (const [host, name] of [
      ["stage-r1", "stage"],
      ["stage-prod", "stage-prod"],
    ]) {
      if (!readFileSync(landed(host, "stage.bin")).equals(bytes))
        fail(`${name}'s file did not land in ${host}/ byte for byte`);
    }
    const fetchedShown = await evaluate(
      `[...document.querySelectorAll(${json(`${JOB_TAB} [data-job-fetched]`)})].map((e) => e.dataset.jobFetched).sort()`,
    );
    if (
      json(fetchedShown) !==
      json([landed("stage-prod", "stage.bin"), landed("stage-r1", "stage.bin")])
    )
      fail(`the running job shows the files as ${json(fetchedShown)}`);
    await screenshot("fetch-job-fetched");
    step(
      "the fetch job brings the file into <folder>/<host>/ for each host, byte for byte, and each ends Fetched with the path shown",
    );

    // The kept run: the folder, and each host's file with its checksum.
    await clickOn(`${JOB_TAB} [data-job=view]`);
    await until("the fetch run's tab", () =>
      exists(`${RUN_TAB} [data-run-fetch]`),
    );
    const fetchedRun = await evaluate(`(() => {
      const d = document.querySelector(${json(RUN_TAB)});
      return {
        folder: d.querySelector("[data-run-fetch-folder]")?.textContent.trim() ?? "",
        hosts: Object.fromEntries([...d.querySelectorAll("[data-run-host]")].map(
          (r) => [r.dataset.runHost, {
            state: r.dataset.hostState,
            path: r.querySelector("[data-run-fetched]")?.dataset.runFetched ?? "",
            sha256: r.querySelector("[data-run-fetched-sha256]")?.textContent.trim() ?? "",
          }])),
        saveTitle: d.querySelector("[data-save-job=open]")?.title ?? "",
      };
    })()`);
    if (fetchedRun.folder !== fetchedInto)
      fail(`the run keeps the folder ${fetchedRun.folder}`);
    for (const [host, name] of [
      [r1, "stage-r1"],
      [prod, "stage-prod"],
    ]) {
      const entry = fetchedRun.hosts[host];
      if (
        entry?.state !== "done" ||
        entry.path !== landed(name, "stage.bin") ||
        !entry.sha256.endsWith(hash("sha256"))
      )
        fail(`the run keeps ${host} as ${json(entry)}`);
    }
    if (!fetchedRun.saveTitle.includes("cannot be saved"))
      fail(`the fetch run can be saved as a job: ${fetchedRun.saveTitle}`);
    await screenshot("fetch-job-run");
    step(
      "its kept run shows the folder and, for each host, the saved path and SHA-256; saving it as a job is refused with the reason",
    );

    // Run again: nothing already there is replaced.
    await clickOn(`${RUN_TAB} [data-run-action=again]`);
    await until("the fetch run again's pre-flight", () => atStep("preflight"));
    await confirmAndStart();
    await finished();
    for (const host of ["stage-r1", "stage-prod"]) {
      if (!readFileSync(landed(host, "stage (2).bin")).equals(bytes))
        fail(`run again did not leave ${host}/stage (2).bin`);
      if (!readFileSync(landed(host, "stage.bin")).equals(bytes))
        fail(`run again changed ${host}/stage.bin`);
    }
    step(
      "run again keeps the files already there and saves the new ones as stage (2).bin",
    );
    await clickOn(`${JOB_TAB} [data-job=close]`);
    await until("the job tab closed", async () => !(await exists(JOB_TAB)));
    await closeTabOf(evaluate, RUN_TAB);
  } finally {
    if (savedPlatforms === null) rmSync(platformsFile, { force: true });
    else writeFileSync(platformsFile, savedPlatforms);
    rmSync(folder, { recursive: true, force: true });
    rmSync(localFolder, { recursive: true, force: true });
  }
}
