// Areas of the end-to-end smoke test (scripts/smoke.mjs). Sessions in windows of their own.

import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  SHOWN_SESSION,
  TELNET_PORT,
  UNSUPPORTED_PORT,
  appData,
  checkContrast,
  checkOwnFrame,
  closePreferences,
  closeWithButton,
  connectTarget,
  connectWindow,
  evaluateIn,
  fail,
  foldedToolEntries,
  mouseClick,
  moveToNewWindow,
  narrowFrame,
  openPreferences,
  openRoot,
  pageTargets,
  paletteChoose,
  paneTool,
  pressIn,
  reachable,
  readClipboard,
  reloadPage,
  restartApp,
  screenOf,
  sessionAction,
  sessionWindowLabels,
  showSideView,
  systemSshOnPath,
  systemSshRuns,
  tabsIn,
  until,
  windowCommand,
  windowOpen,
  workspace,
  writeClipboard,
} from "./helpers.mjs";

/** How many times the split panes' typing is done (see the top). */
const SPLIT_TYPING_REPEAT = Number(process.env.SMOKE_SPLIT_TYPING_REPEAT || 1);

/**
 * A session window kept over a restart (#233), with nothing open: two
 * telnet hosts, one of them production, go to a session window, which is
 * maximized. The restarted app offers the last layout with that window, and
 * restoring it opens the window maximized with both tabs closed and nothing
 * connected; Connect all there leaves the production host to its own
 * button. Resolves to the last page, its window open no longer.
 */
export async function keptSessionWindows({ app, devtools, evaluate, step }) {
  const CTRL = 2;
  const layoutsFile = join(appData, "layouts.json");
  const hosts = ["again-r1", "again-prod"];
  const file = (host) => join(workspace, `${host}.yaml`);
  const has = (page, selector) =>
    page(`!!document.querySelector(${JSON.stringify(selector)})`);
  const states = async (page) =>
    Object.fromEntries(
      (await tabsIn(page)).map((each) => [each.name, each.state]),
    );
  const telnet = `address: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\n`;
  writeFileSync(file("again-r1"), telnet);
  writeFileSync(file("again-prod"), `${telnet}environment: production\n`);

  const paletteConnect = async (client, page, host) => {
    await pressIn(client, "k", "KeyK", 75, CTRL);
    await until("the palette", () => has(page, "input[name=palette-query]"));
    await paletteChoose(page, host, `[data-hit="${host}.yaml"]`);
    await until(
      `${host} connected`,
      async () => (await states(page))[host] === "connected",
    );
  };
  await paletteConnect(devtools, evaluate, "again-r1");
  const window = await moveToNewWindow(evaluate, "again-r1");
  await paletteConnect(window.devtools, window.evaluate, "again-prod");
  await windowCommand(window.evaluate, "toggle_maximize");
  await until("the session window maximized", () =>
    windowCommand(window.evaluate, "is_maximized"),
  );
  await until("the session window kept, maximized", () => {
    if (!existsSync(layoutsFile)) return false;
    const kept = readFileSync(layoutsFile, "utf8");
    return (
      hosts.every((host) => kept.includes(host)) &&
      /"maximized":\s*true/.test(kept)
    );
  });
  window.devtools.close();

  const next = await restartApp(app, devtools);
  const main = next.evaluate;
  await until("the last layout offered", () =>
    has(main, "[data-layout-offer]"),
  );
  const offer = await main(
    `document.querySelector("[data-layout-offer]").textContent.replace(/\\s+/g, " ")`,
  );
  if (!/1 session window/.test(offer))
    fail(`the offer does not name the session window: ${offer}`);
  if ((await sessionWindowLabels()).length > 0)
    fail("a session window opened before the layout was restored");
  await mouseClick(main, "[data-layout-restore]");
  const label = await until(
    "the session window back",
    async () => (await sessionWindowLabels())[0],
  );
  const back = await connectWindow(label);
  const there = back.evaluate;
  await until("its tabs back", async () => (await tabsIn(there)).length === 2);
  // Nothing connects by itself: give a connection time to show.
  await sleep(1500);
  const closed = await states(there);
  if (hosts.some((host) => closed[host] !== "disconnected"))
    fail(`the restored session window shows ${JSON.stringify(closed)}`);
  if (!(await windowCommand(there, "is_maximized")))
    fail("the session window did not come back maximized");
  step(
    "after a restart the last layout brought its session window back, maximized, every tab closed",
  );

  await mouseClick(there, "[data-connect-all]");
  await until(
    "again-r1 connected by Connect all",
    async () => (await states(there))["again-r1"] === "connected",
  );
  await sleep(1500);
  if ((await states(there))["again-prod"] !== "disconnected")
    fail("Connect all in a session window connected a production host");
  const production = (await tabsIn(there)).find(
    (each) => each.name === "again-prod",
  );
  await mouseClick(there, `[data-tab-bar] [data-tab="${production.id}"]`);
  const connect = `.slot[data-tab="${production.id}"][data-active] [data-closed-connect]`;
  await until("the production host's closed bar", () =>
    there(
      `!!document.querySelector(${JSON.stringify(connect)})?.textContent.includes("(production)")`,
    ),
  );
  await mouseClick(there, connect);
  await until(
    "the production host connected from its button",
    async () => (await states(there))["again-prod"] === "connected",
  );
  step(
    "Connect all in the restored window left the production host to its own button",
  );

  await closeWithButton(there);
  await until("the session window's close question", () =>
    has(there, "[data-confirm-close-window]"),
  );
  await mouseClick(there, "[data-close-window=close]", { mayClose: true });
  back.devtools.close();
  await until(
    "the session window closed",
    async () => !(await windowOpen(label)),
  );
  for (const host of hosts) rmSync(file(host), { force: true });
  return next;
}

/**
 * Runs the shell command `command` with `args` in the page `evaluate`
 * reaches, and resolves to its answer (an error fails the smoke).
 */
async function invokeIn(evaluate, command, args = {}) {
  const key = `__smokeInvoke_${command}`;
  await evaluate(`(() => {
    window.${key} = null;
    window.__TAURI_INTERNALS__
      .invoke(${JSON.stringify(command)}, ${JSON.stringify(args)})
      .then((value) => (window.${key} = { value }), (error) => (window.${key} = { error: String(error) }));
  })()`);
  const answer = await until(`the answer to ${command}`, () =>
    evaluate(`window.${key}`),
  );
  if (answer.error !== undefined) fail(`${command}: ${answer.error}`);
  return answer.value;
}

/**
 * The palette in a session window and closing session windows (#88): after
 * safetyInSessionWindows (lab-r9 open and connected in the main window).
 * Ctrl+K there connects a telnet host into that window, and a snippet
 * found with > goes to that window's active terminal. Closing the window
 * with live sessions asks: Cancel keeps it, Dock back brings both back
 * connected, and Close them (another window) ends its session.
 */
export async function closingSessionWindows({ evaluate, screenshot, step }) {
  const CTRL = 2;
  const writeHost = () =>
    writeFileSync(
      join(workspace, "win-telnet.yaml"),
      `address: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\n`,
    );
  writeHost();
  const window = await moveToNewWindow(evaluate, "lab-r9");
  const there = window.evaluate;
  const openPalette = async () => {
    await pressIn(window.devtools, "k", "KeyK", 75, CTRL);
    await until("the palette in the session window", () =>
      there(`!!document.querySelector("input[name=palette-query]")`),
    );
  };

  // The palette connects a host into this window.
  await openPalette();
  await paletteChoose(there, "win-telnet", '[data-hit="win-telnet.yaml"]');
  await until("win-telnet connected in the session window", async () =>
    (await tabsIn(there)).some(
      (each) => each.name === "win-telnet" && each.state === "connected",
    ),
  );
  if ((await tabsIn(evaluate)).some((each) => each.name === "win-telnet"))
    fail("the session window's palette opened win-telnet in the main window");
  step(
    "Ctrl+K in a session window found win-telnet and connected it into that window",
  );

  // A snippet found there goes to that window's active terminal.
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  writeFileSync(snippetsFile, "Window check: later 0 window-snippet-ok\n");
  try {
    const lab = (await tabsIn(there)).find((each) => each.name === "lab-r9");
    await mouseClick(there, `[data-tab-bar] [data-tab="${lab.id}"]`);
    await until("lab-r9 active in its window", () =>
      there(
        `!!document.querySelector('.slot[data-tab="${lab.id}"][data-active]')`,
      ),
    );
    await openPalette();
    await paletteChoose(
      there,
      ">window check",
      '[data-snippet-hit="Window check"]',
    );
    await until("the snippet ran in lab-r9, in the session window", async () =>
      /(^|\n|\$ )window-snippet-ok\s*(\n|$)/.test(
        await screenOf(there, `.slot[data-tab="${lab.id}"]`),
      ),
    );
  } finally {
    if (savedSnippets === null) rmSync(snippetsFile, { force: true });
    else writeFileSync(snippetsFile, savedSnippets);
  }
  step(
    "a snippet found with > in the session window's palette ran in its active terminal",
  );

  // Closing asks; Cancel keeps the window and its sessions.
  const question = () =>
    there(
      `document.querySelector("[data-confirm-close-window]")?.textContent ?? null`,
    );
  await closeWithButton(there);
  const asked = await until("the session window's close question", question);
  if (!/lab-r9/.test(asked) || !/win-telnet/.test(asked))
    fail(`the close question names: ${asked}`);
  if (screenshot) await screenshot("session-window-close-question");
  await mouseClick(there, `[data-close-window=cancel]`);
  await until(
    "the close question gone",
    async () => (await question()) === null,
  );
  await sleep(500);
  if (!(await windowOpen(window.label)))
    fail("Cancel closed the session window");
  const kept = await tabsIn(there);
  if (
    !["lab-r9", "win-telnet"].every((name) =>
      kept.some((each) => each.name === name && each.state === "connected"),
    )
  )
    fail(`after Cancel the window shows ${JSON.stringify(kept)}`);
  step(
    "closing a session window with live sessions asked; Cancel kept it and both sessions",
  );

  // Dock back: both reach the main window, still connected.
  await closeWithButton(there);
  await until("the close question again", question);
  await mouseClick(there, `[data-close-window=dock]`, { mayClose: true });
  window.devtools.close();
  await until(
    "the session window closed",
    async () => !(await windowOpen(window.label)),
  );
  await until("both sessions docked back, connected", async () => {
    const shown = await tabsIn(evaluate);
    return ["lab-r9", "win-telnet"].every((name) =>
      shown.some((each) => each.name === name && each.state === "connected"),
    );
  });
  step(
    "Dock back closed the window and returned both sessions to the main window, connected",
  );

  // Close them: the window goes and its session ends.
  const second = await moveToNewWindow(evaluate, "win-telnet");
  await closeWithButton(second.evaluate);
  await until("the second window's close question", () =>
    second.evaluate(`!!document.querySelector("[data-confirm-close-window]")`),
  );
  await mouseClick(second.evaluate, `[data-close-window=close]`, {
    mayClose: true,
  });
  second.devtools.close();
  await until(
    "the second session window closed",
    async () => !(await windowOpen(second.label)),
  );
  await sleep(500);
  if ((await tabsIn(evaluate)).some((each) => each.name === "win-telnet"))
    fail("Close them docked win-telnet back");
  const live = await invokeIn(evaluate, "session_windows_live", {
    workspace: null,
  });
  if (live !== 0) fail(`after Close them, ${live} live in session windows`);
  step("Close them closed the session window and ended its session");
}

/**
 * A session in a window of its own reconnects by itself (#537), though that
 * window never read the workspace: after closingSessionWindows (lab-r9
 * connected in the main window). lab-r9 gets `auto_reconnect` for the time
 * of this step, moves out, loses its connection there and is docked back
 * connected. (Not done beside the countdown's own steps: those run before
 * `sessionWindows`, which counts on opening session-1.)
 */
export async function reconnectInSessionWindow({ evaluate, step }) {
  const file = join(workspace, "lab-r9.yaml");
  const saved = readFileSync(file, "utf8");
  const { root } = await invokeIn(evaluate, "workspace_current");
  const setTo = (value) =>
    until(`auto_reconnect ${value} on lab-r9`, async () => {
      const settings = await invokeIn(evaluate, "settings_resolve", {
        workspace: root,
        item: { kind: "host", id: "lab-r9.yaml" },
      });
      return settings.auto_reconnect.value === value;
    });
  writeFileSync(file, `${saved.trimEnd()}\nauto_reconnect: true\n`);
  try {
    await setTo(true);
    const window = await moveToNewWindow(evaluate, "lab-r9");
    const there = window.evaluate;
    await there(
      `document.querySelector(${JSON.stringify(`${SHOWN_SESSION} .terminal textarea`)}).focus()`,
    );
    for (const char of "drop\r") {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await window.devtools.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await window.devtools.send("Input.dispatchKeyEvent", {
        type: "keyUp",
        ...key,
      });
    }
    await until("the countdown in the session window", () =>
      there(
        `!!document.querySelector(${JSON.stringify(`${SHOWN_SESSION} [data-auto-reconnect]`)})`,
      ),
    );
    await until("lab-r9 reconnected by itself in its window", async () =>
      (await tabsIn(there)).some(
        (each) => each.name === "lab-r9" && each.state === "connected",
      ),
    );
    await sessionAction(there, "dock", SHOWN_SESSION);
    window.devtools.close();
    await until("lab-r9 docked back, connected", async () =>
      (await tabsIn(evaluate)).some(
        (each) => each.name === "lab-r9" && each.state === "connected",
      ),
    );
    await until(
      "the session window closed",
      async () => !(await windowOpen(window.label)),
    );
  } finally {
    writeFileSync(file, saved);
  }
  await setTo(false);
  step(
    "a session moved to a window of its own reconnected there by itself after a lost connection",
  );
}

/** How long the app's connections are watched after a page crashed (#447). */
const CRASH_WATCHED_MS = 15_000;

/**
 * A session window whose page crashes while the window stays open (#89):
 * after closingSessionWindows (lab-r9 connected in the main window).
 * lab-r9 is moved out, and `Page.crash` kills that page's renderer, twice:
 * quiet, then flooding. Each time the shell takes the session to the main
 * window, connected, saying its earlier output was lost (the flood
 * scrolls that line away: checked the first time), and closes the dead
 * window; the flood keeps flowing (flow control released).
 */
export async function crashedSessionWindow({ evaluate, devtools, step }) {
  const CTRL = 2;
  const typeIn = async (client, text) => {
    for (const char of text) {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  };
  const focusShown = (target) =>
    target(
      `document.querySelector(${JSON.stringify(`${SHOWN_SESSION} .terminal textarea`)}).focus()`,
    );
  /** Every line of the terminal in `slot` of the main window. */
  const everyLine = (slot) =>
    evaluate(`(() => {
      const buffer = document.querySelector(${JSON.stringify(`${slot} .terminal`)}).xterm.buffer.normal;
      const lines = [];
      for (let y = 0; y < buffer.length; y++)
        lines.push(buffer.getLine(y)?.translateToString(true) ?? "");
      return lines;
    })()`);
  /**
   * Moves lab-r9 out, types `typed` there, waits for its screen to match
   * `shows`, crashes the window's page and resolves to the slot of lab-r9
   * back in the main window, shown, once the dead window has closed.
   */
  const crashWith = async (typed, shows) => {
    const known = new Set((await tabsIn(evaluate)).map((each) => each.id));
    const window = await moveToNewWindow(evaluate, "lab-r9");
    await focusShown(window.evaluate);
    await typeIn(window.devtools, typed);
    await until(`${shows} in the session window`, async () =>
      shows.test(await screenOf(window.evaluate, SHOWN_SESSION)),
    );
    window.devtools.send("Page.crash").catch(() => {});
    await until(
      "the crashed session window closed",
      async () => !(await windowOpen(window.label)),
    );
    window.devtools.close();
    const arrived = await until(
      "lab-r9 in the main window, connected",
      async () =>
        (await tabsIn(evaluate)).find(
          (each) =>
            !known.has(each.id) &&
            each.name === "lab-r9" &&
            each.state === "connected",
        ),
    ).catch(async (error) =>
      fail(
        `${error.message}: the main window shows ${JSON.stringify(await tabsIn(evaluate))}`,
      ),
    );
    const slot = `.slot[data-tab="${arrived.id}"]`;
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${arrived.id}"]`);
    await until("lab-r9 shown", () =>
      evaluate(`!!document.querySelector('${slot}[data-active]')`),
    );
    if ((await sessionWindowLabels()).length !== 0)
      fail(`a session window is left: ${await sessionWindowLabels()}`);
    if (
      (await invokeIn(evaluate, "session_windows_live", {
        workspace: null,
      })) !== 0
    )
      fail("the crashed window's session is still counted in a session window");
    return slot;
  };

  // A quiet session: its earlier output is lost, and it says so.
  // (Its output, not the command typed: all of it reached the page.)
  let slot = await crashWith(
    "later 0 before-crash\r",
    /(^|\n|\$ )before-crash\s*(\n|$)/,
  );
  const lines = await everyLine(slot);
  if (!lines.some((line) => line.includes("earlier output was lost")))
    fail(
      `the session taken from the crashed window did not say its output was lost: ${JSON.stringify(lines)}`,
    );
  if (lines.some((line) => line.includes("before-crash")))
    fail("the crashed window's output reached the main window");
  await focusShown(evaluate);
  await typeIn(devtools, "later 0 after-crash\r");
  await until("typing after the crash", async () =>
    /(^|\n|\$ )after-crash\s*(\n|$)/.test(await screenOf(evaluate, slot)),
  );
  step(
    "a crashed session window closed, its session reached the main window connected, saying earlier output was lost, and took typing",
  );

  // A flooding one: flow control was released. The flood goes on here,
  // and Ctrl+C's prompt comes after all of it (were flow control still
  // paused, it never would).
  slot = await crashWith("flood\r", /flood flood/);
  await until("the flood flowing in the main window", async () =>
    (await screenOf(evaluate, slot)).includes("flood flood"),
  );
  await focusShown(evaluate);
  await pressIn(devtools, "c", "KeyC", 67, CTRL);
  await until("the prompt after Ctrl+C", async () =>
    /\^C\s*\S*[$#>]\s*$/.test(await screenOf(evaluate, slot)),
  );
  step(
    "the session flooding when its window crashed kept flowing in the main window and stopped with Ctrl+C",
  );

  // What a crash makes WebView2 do by itself can come late (#447): the watch
  // on the app's connections goes on before the next step begins.
  await sleep(CRASH_WATCHED_MS);
  step(
    `in the ${CRASH_WATCHED_MS / 1000} s after two crashed pages the app connected nowhere by itself`,
  );
}

/** When a stopped page is said (PAGE_ANSWER_WAIT plus one question's
 * period, PAGE_ASK_EVERY). */
const HUNG_AFTER_MS = 12_000;

/**
 * A session window whose page hangs without crashing (#120), after
 * crashedSessionWindow (lab-r9 in the main window, connected). Its page is
 * stopped on purpose (an endless loop run there);
 * it leaves the shell's question unanswered for 10 s (the core's
 * `PAGE_ANSWER_WAIT`, asked every 2 s), and the main window says so and
 * offers to bring its sessions back. First a page busy
 * for a moment only (2 s), which is not taken for hung; then one hung
 * that recovers (the offer withdrawn once it answers); then one that stays
 * hung, whose session Bring them here takes into the main window,
 * connected, saying earlier output was lost, and taking typing; its window
 * is closed. Nothing is evaluated in a hung page (it would never answer).
 */
export async function hungSessionWindow({ evaluate, devtools, step }) {
  const json = (value) => JSON.stringify(value);
  const typeIn = async (client, text) => {
    for (const char of text) {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  };
  const focusShown = (target) =>
    target(
      `document.querySelector(${json(`${SHOWN_SESSION} .terminal textarea`)}).focus()`,
    );
  const notice = () =>
    evaluate(`(() => {
      const notice = document.querySelector("[data-not-answering]");
      return notice ? { window: Number(notice.dataset.notAnswering), text: notice.textContent } : null;
    })()`);
  /** Runs `loop` in the page of `window`, without waiting for it. */
  const stop = (window, loop) => {
    window.devtools
      .send("Runtime.evaluate", {
        expression: `setTimeout(() => { ${loop} }, 0); true`,
      })
      .catch(() => {});
  };
  const listed = () => invokeIn(evaluate, "session_windows_list");

  const known = new Set((await tabsIn(evaluate)).map((each) => each.id));
  const window = await moveToNewWindow(evaluate, "lab-r9");
  const id = Number(window.label.replace("session-", ""));
  await focusShown(window.evaluate);
  await typeIn(window.devtools, "later 0 before-hang\r");
  await until("before-hang in the session window", async () =>
    /(^|\n|\$ )before-hang\s*(\n|$)/.test(
      await screenOf(window.evaluate, SHOWN_SESSION),
    ),
  );

  // Busy for a moment: not taken for hung.
  stop(window, "const end = Date.now() + 2000; while (Date.now() < end) {}");
  await until(
    "the busy page answering again",
    () => window.evaluate("true"),
    20_000,
  );
  await sleep(HUNG_AFTER_MS + 2000);
  if (await notice())
    fail(`a page busy for 2 s was taken for hung: ${json(await notice())}`);
  step(
    "a session window's page busy for 2 s was not taken for one that does not answer",
  );

  // Hung, then recovered: the offer comes, and goes once it answers.
  stop(
    window,
    `const end = Date.now() + ${HUNG_AFTER_MS + 15_000}; while (Date.now() < end) {}`,
  );
  const offered = await until(
    "the main window saying the session window is not answering",
    notice,
    HUNG_AFTER_MS + 15_000,
  );
  if (offered.window !== id || !offered.text.includes("lab-r9"))
    fail(`the main window says ${json(offered)}`);
  await until(
    "the recovered page answering",
    () => window.evaluate("true"),
    60_000,
  );
  await until(
    "the offer withdrawn once the page answers",
    async () => !(await notice()),
  );
  await focusShown(window.evaluate);
  await typeIn(window.devtools, "later 0 recovered\r");
  await until("typing in the recovered window", async () =>
    /(^|\n|\$ )recovered\s*(\n|$)/.test(
      await screenOf(window.evaluate, SHOWN_SESSION),
    ),
  );
  step(
    "a session window's page that stopped answering was said in the main window, with its session's name; once it answered again the offer went and its session took typing there",
  );

  // Hung for good: its session comes back.
  stop(window, "for (;;) {}");
  await until(
    "the main window saying the session window is not answering",
    notice,
    HUNG_AFTER_MS + 15_000,
  );
  await mouseClick(evaluate, "[data-not-answering-action=take-back]");
  await until(
    "the hung window closed",
    async () => (await listed()).length === 0,
  );
  window.devtools.close();
  const arrived = await until(
    "lab-r9 in the main window, connected",
    async () =>
      (await tabsIn(evaluate)).find(
        (each) =>
          !known.has(each.id) &&
          each.name === "lab-r9" &&
          each.state === "connected",
      ),
  ).catch(async (error) =>
    fail(
      `${error.message}: the main window shows ${json(await tabsIn(evaluate))}`,
    ),
  );
  const slot = `.slot[data-tab="${arrived.id}"]`;
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${arrived.id}"]`);
  await until("lab-r9 shown", () =>
    evaluate(`!!document.querySelector('${slot}[data-active]')`),
  );
  if (await notice()) fail("the offer stayed after the sessions came back");
  const lines = await evaluate(`(() => {
    const buffer = document.querySelector(${json(`${slot} .terminal`)}).xterm.buffer.normal;
    const lines = [];
    for (let y = 0; y < buffer.length; y++)
      lines.push(buffer.getLine(y)?.translateToString(true) ?? "");
    return lines;
  })()`);
  if (!lines.some((line) => line.includes("earlier output was lost")))
    fail(
      `the session taken from the hung window did not say its output was lost: ${json(lines)}`,
    );
  if (
    (await invokeIn(evaluate, "session_windows_live", { workspace: null })) !==
    0
  )
    fail("the hung window's session is still counted in a session window");
  await focusShown(evaluate);
  await typeIn(devtools, "later 0 after-hang\r");
  await until("typing after the hang", async () =>
    /(^|\n|\$ )after-hang\s*(\n|$)/.test(await screenOf(evaluate, slot)),
  );
  step(
    "a session window's page hung for good: Bring them here took its session into the main window, connected, saying earlier output was lost, and taking typing; the hung window closed",
  );
}

/**
 * Dragging a tab out of its window (#209), with lab-r9 in the main window,
 * connected, as the areas before leave it. Escape calls a drag off. Dropped
 * outside every window the tab gets a window of its own; dragged from there
 * over the main window's tabs, those say that it would go there, and it is
 * dropped before the first of them. Its scrollback goes along both times.
 * After hungSessionWindow, for the same reason as the area that follows.
 */
export async function tabsDraggedBetweenWindows({ evaluate, devtools, step }) {
  const json = (value) => JSON.stringify(value);
  const NAME = "lab-r9";
  const lab = async (page) =>
    (await tabsIn(page)).find(
      (each) => each.name === NAME && each.state === "connected",
    );
  const boxOf = (page, selector) =>
    page(`(() => {
      const box = document.querySelector(${json(selector)}).getBoundingClientRect();
      return { left: box.left, top: box.top, width: box.width, height: box.height };
    })()`);
  /** Where a page starts on the desktop, its scale, its size, and that of
   * its window, which can be larger: the DevTools protocol made the page of
   * the main window smaller, not the window. */
  const frameOf = async (page) => {
    const { x, y } = await windowCommand(page, "inner_position");
    const scale = await windowCommand(page, "scale_factor");
    const size = await page("({ width: innerWidth, height: innerHeight })");
    const outer = await windowCommand(page, "outer_size");
    return { x, y, scale, ...size, outer };
  };
  /** What the app would do with a drop there (it moves nothing). */
  const dropAt = (page, tab, { x, y }) =>
    invokeIn(page, "tab_drop", { tab, x, y, ratio: 1 }).catch(
      (error) => error.message,
    );
  /** Takes `tab` by its title and holds it at `to` of the page. */
  const hold = async (window, tab, to) => {
    const selector = `[data-tab-bar] [data-tab="${tab}"] [data-tab-name]`;
    const box = await boxOf(window.evaluate, selector);
    const from = { x: box.left + 8, y: box.top + box.height / 2 };
    const mouse = (type, at, more = {}) =>
      window.devtools.send("Input.dispatchMouseEvent", {
        type,
        x: at.x,
        y: at.y,
        ...more,
      });
    const held = { button: "left", buttons: 1 };
    await mouse("mouseMoved", from);
    await mouse("mousePressed", from, { ...held, clickCount: 1 });
    await mouse("mouseMoved", { x: from.x + 20, y: from.y }, held);
    await until(`tab ${tab} dragged`, () =>
      window.evaluate(
        `!!document.querySelector('[data-tab-bar] [data-tab="${tab}"].dragging')`,
      ),
    );
    await mouse("mouseMoved", to, held);
    return () => mouse("mouseReleased", to, { button: "left", clickCount: 1 });
  };
  const typeIn = async (client, text) => {
    for (const char of text) {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  };
  /** The whole buffer: what went along with the tab. */
  const text = (page, tab) =>
    page(`(() => {
      const buffer = document.querySelector('.slot[data-tab="${tab}"] .terminal')?.xterm?.buffer.normal;
      let text = "";
      for (let y = 0; y < (buffer?.length ?? 0); y++)
        text += (buffer.getLine(y)?.translateToString(true) ?? "") + "\\n";
      return text;
    })()`);
  const said = (word) => new RegExp(`(^|\\n|\\$ )${word}\\s*(\\n|$)`);
  const say = async (window, tab, word) => {
    await window.evaluate(
      `document.querySelector('.slot[data-tab="${tab}"] .terminal textarea').focus()`,
    );
    await typeIn(window.devtools, `later 0 ${word}\r`);
    await until(`${word} answered`, async () =>
      said(word).test(await text(window.evaluate, tab)),
    );
  };

  const main = { evaluate, devtools };
  const before = await lab(evaluate);
  if (!before) fail(`no connected ${NAME}: ${json(await tabsIn(evaluate))}`);
  const known = new Set(await sessionWindowLabels());
  const opened = async () =>
    (await sessionWindowLabels()).find((label) => !known.has(label));
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${before.id}"]`);
  await until(`${NAME} shown`, () =>
    evaluate(
      `!!document.querySelector('.slot[data-tab="${before.id}"][data-active]')`,
    ),
  );
  await say(main, before.id, "before-drag");

  // Right of the window and low: the new window opens there, clear of the
  // main window's tabs.
  const page = await frameOf(evaluate);
  const beside = {
    x: Math.max(page.width, page.outer.width / page.scale) + 100,
    y: page.height - 20,
  };
  let release = await hold(main, before.id, beside);
  await pressIn(devtools, "Escape", "Escape", 27, 0);
  await release();
  // Long enough for a window to have been asked for.
  await sleep(1000);
  if ((await lab(evaluate))?.id !== before.id || (await opened()))
    fail(`Escape did not call the drag off: ${json(await tabsIn(evaluate))}`);
  step("Escape called off a tab dragged out of its window");

  release = await hold(main, before.id, beside);
  await release();
  const label = await until(
    "a window for the tab dropped outside",
    opened,
  ).catch(async (error) =>
    fail(
      `${error.message}: ${json({ page, beside, drop: await dropAt(evaluate, before.id, beside) })}`,
    ),
  );
  const window = await connectWindow(label);
  const there = await until(`${NAME} connected there`, () =>
    lab(window.evaluate),
  );
  if ((await tabsIn(evaluate)).some((each) => each.id === before.id))
    fail("the tab dropped outside stayed in the main window");
  await until("its scrollback there", async () =>
    said("before-drag").test(await text(window.evaluate, there.id)),
  );
  await say(window, there.id, "own-window");
  step(
    "a tab dropped outside every window got a window of its own, connected, its scrollback along",
  );

  // Over the main window's first tab, near its left edge: before it.
  const bar = await evaluate(
    `document.querySelector("[data-tab-bar]").dataset.tabBar`,
  );
  const barTabs = `[data-tab-bar="${bar}"] [data-tab]`;
  await evaluate(
    `document.querySelector(${json(barTabs)}).scrollIntoView({ inline: "start", block: "nearest" })`,
  );
  const first = await boxOf(evaluate, barTabs);
  if (
    !(await evaluate(
      `!!document.elementFromPoint(${first.left + 4}, ${first.top + first.height / 2})?.closest('[data-tab-bar="${bar}"]')`,
    ))
  )
    fail(`the main window's first tab is not to be reached: ${json(first)}`);
  const home = await frameOf(evaluate);
  const away = await frameOf(window.evaluate);
  const target = {
    x: home.x + (first.left + 4) * home.scale,
    y: home.y + (first.top + first.height / 2) * home.scale,
  };
  const over = {
    x: (target.x - away.x) / away.scale,
    y: (target.y - away.y) / away.scale,
  };
  if (over.x > -20 && over.y > -20 && over.x < away.width + 20)
    fail(
      `the new window covers the main window's tabs: ${json({ home, away, target })}`,
    );
  release = await hold(window, there.id, over);
  await until("the main window's tabs marked", () =>
    evaluate(
      `!!document.querySelector('[data-tab-bar="${bar}"][data-arriving]')`,
    ),
  ).catch(async (error) =>
    fail(
      `${error.message}: ${json({ home, away, target, over, drop: await dropAt(window.evaluate, there.id, over) })}`,
    ),
  );
  await release();
  await until(
    "the emptied window closed",
    async () => !(await windowOpen(label)),
  );
  window.devtools.close();
  const back = await until(`${NAME} back in the main window`, () =>
    lab(evaluate),
  );
  await until(`${NAME} first in the tabs it was dropped on`, async () => {
    const at = await evaluate(
      `Number(document.querySelector(${json(barTabs)})?.dataset.tab)`,
    );
    return at === back.id;
  });
  if (await evaluate(`!!document.querySelector("[data-arriving]")`))
    fail("the main window's tabs stayed marked after the drop");
  await until("its scrollback back", async () => {
    const shown = await text(evaluate, back.id);
    return said("before-drag").test(shown) && said("own-window").test(shown);
  });
  await say(main, back.id, "after-drag");
  step(
    "dragged over the main window its tabs were marked, and the tab dropped before the first went there, its scrollback along; the emptied window closed",
  );
}

/**
 * "Open with the system ssh" in a session window too (#129): a tab that
 * failed against the stand-in that offers only algorithms the app lacks
 * is moved to a window of its own, where its card offers the button. The
 * main window opens the system ssh tab, and the window's own tab goes (its
 * last: the window closes). After hungSessionWindow, so that the session
 * windows sessionWindows names by label are not shifted.
 */
export async function systemSshFromSessionWindow({ evaluate, devtools, step }) {
  // At the workspace's root: the Lab folder of the earlier parts is gone by
  // now. Removed again however the step ends.
  const file = join(workspace, "ancient-win.yaml");
  writeFileSync(
    file,
    `name: ancient-win\naddress: 127.0.0.1\nport: ${UNSUPPORTED_PORT}\ncredential_profile: agent-login\n`,
  );
  try {
    await systemSshFromSessionWindowSteps({ evaluate, devtools, step });
  } finally {
    rmSync(file, { force: true });
  }
}

async function systemSshFromSessionWindowSteps({ evaluate, devtools, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const known = new Set((await tabsIn(evaluate)).map((each) => each.id));
  await pressIn(devtools, "k", "KeyK", 75, 2);
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(evaluate, "ancient-win", '[data-hit="ancient-win.yaml"]');
  const failed = await until("ancient-win failed", async () =>
    (await tabsIn(evaluate)).find(
      (each) =>
        !known.has(each.id) &&
        each.name === "ancient-win" &&
        each.state === "disconnected",
    ),
  );
  const failedSlot = `.slot[data-tab="${failed.id}"]`;
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${failed.id}"]`);
  await until("ancient-win shown with its card", () =>
    exists(
      `${failedSlot}[data-active] [data-negotiation-failure=unsupported] [data-system-ssh]`,
    ),
  );
  const before = new Set(await sessionWindowLabels());
  await sessionAction(evaluate, "open-in-window", SHOWN_SESSION);
  const label = await until("the new session window", async () =>
    (await sessionWindowLabels()).find((each) => !before.has(each)),
  );
  const window = await connectWindow(label);
  const button = "[data-negotiation-failure=unsupported] [data-system-ssh]";
  await until("the card's system ssh button in the session window", () =>
    window.evaluate(`!!document.querySelector(${json(button)})`),
  );
  if (!systemSshOnPath()) {
    console.log(
      "SKIPPED: no ssh client on the PATH, so the system ssh is not opened from a session window",
    );
    await closeWithButton(window.evaluate);
    window.devtools.close();
    await until(
      "the session window closed",
      async () => !(await windowOpen(label)),
    );
    return;
  }
  const inMain = new Set((await tabsIn(evaluate)).map((each) => each.id));
  await mouseClick(window.evaluate, button, { mayClose: true });
  window.devtools.close();
  await until(
    "the session window closed with its last tab",
    async () => !(await windowOpen(label)),
  );
  const opened = await until(
    "the system ssh tab in the main window",
    async () =>
      (await tabsIn(evaluate)).find(
        (each) => !inMain.has(each.id) && each.name === "ancient-win",
      ),
  ).catch(async (error) =>
    fail(
      `${error.message}: the main window shows ${json(await tabsIn(evaluate))}`,
    ),
  );
  const slot = `.slot[data-tab="${opened.id}"]`;
  await mouseClick(evaluate, `[data-tab-bar] [data-tab="${opened.id}"]`);
  await until("the system ssh tab shown", () => exists(`${slot}[data-active]`));
  await until("the system ssh tab marked Insecure", async () =>
    evaluate(
      `document.querySelector(${json(`${slot} [data-insecure]`)})?.textContent.trim() === "Insecure"`,
    ),
  );
  if (!(await exists(`${slot} [data-session-protocol=local]`)))
    fail("the tab opened from the session window is not the system ssh tab");
  if (systemSshRuns()) {
    // The client fetched the stand-in's key: no to it ends the tab.
    await until(
      "the stand-in's host key asked about",
      () =>
        exists(
          `${slot} [data-host-key=first-use] [data-decision=cancel]:not(:disabled)`,
        ),
      30_000,
    );
    await mouseClick(evaluate, `${slot} [data-decision=cancel]`);
  } else {
    console.log(
      "SKIPPED: the ssh client on the PATH does not run here (ssh -V fails), so its host-key card is not checked from a session window",
    );
    // Ended by hand if the client has not ended by itself.
    const state = (await tabsIn(evaluate)).find(
      (each) => each.id === opened.id,
    )?.state;
    if (state !== "disconnected")
      await sessionAction(evaluate, "disconnect", SHOWN_SESSION).catch(
        () => {},
      );
  }
  await until(
    "the system ssh tab ended",
    async () =>
      (await tabsIn(evaluate)).find((each) => each.id === opened.id)?.state ===
      "disconnected",
    30_000,
  );
  await mouseClick(
    evaluate,
    `[data-tab-bar] [data-tab="${opened.id}"] [data-tab-close]`,
  );
  await until("the system ssh tab closed", async () => !(await exists(slot)));
  step(
    "a tab that failed for unsupported algorithms, moved to a session window, offered Open with the system ssh there: the main window opened the system ssh tab, marked Insecure, and the session window closed with its last tab",
  );
}

/**
 * Closing the main window with a live session in a session window (#88),
 * at the end of the first run: asked once (Cancel keeps everything open),
 * then Close all ends the app and every window. The session is a telnet
 * host found with the palette (it asks for nothing).
 */
export async function quittingWithLiveSessions({
  app,
  evaluate,
  devtools,
  step,
}) {
  writeFileSync(
    join(workspace, "win-telnet.yaml"),
    `address: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\n`,
  );
  await pressIn(devtools, "k", "KeyK", 75, 2);
  await until("the palette", () =>
    evaluate(`!!document.querySelector("input[name=palette-query]")`),
  );
  await paletteChoose(evaluate, "win-telnet", '[data-hit="win-telnet.yaml"]');
  await until("win-telnet connected", async () =>
    (await tabsIn(evaluate)).some(
      (each) => each.name === "win-telnet" && each.state === "connected",
    ),
  );
  const window = await moveToNewWindow(evaluate, "win-telnet");
  window.devtools.close();
  // #124: a job that runs when the app closes (the jobs step's hang
  // snippet on its device, started over the shell's commands as the job
  // tab does): the question names it, and closing cancels it.
  const json = (value) => JSON.stringify(value);
  const snippetsFile = join(workspace, "_snippets.yaml");
  const savedSnippets = existsSync(snippetsFile)
    ? readFileSync(snippetsFile, "utf8")
    : null;
  writeFileSync(snippetsFile, `${savedSnippets ?? ""}Close check: hang\n`);
  // Planned once the app has read the snippet (a refusal is tried again).
  const planned = await until("the job to close on planned", async () => {
    const plan = await invokeIn(evaluate, "job_plan", {
      workspace: await openRoot(evaluate),
      target: { kind: "hosts", ids: ["Jobs/jobs-r1.yaml"] },
      step: { kind: "snippet", name: "Close check", answers: {} },
    });
    return plan.hosts.length === 1 && plan;
  });
  // Start names its plan and the production hosts confirmed for it (#121).
  const started = await invokeIn(evaluate, "job_start", {
    plan: planned.id,
    confirmedProduction: planned.production,
    label: "jobs-r1",
  });
  const hangRunning = async () => {
    const live = (await invokeIn(evaluate, "jobs_live")).find(
      (job) => job.run === started.run,
    );
    if (live?.states?.["Jobs/jobs-r1.yaml"]?.kind === "running") return true;
    // Not running (yet): what it is, for the time-out's message.
    throw new Error(json(live));
  };
  await until("the job closing will cancel, running", hangRunning);
  const question = () =>
    evaluate(
      `document.querySelector("[data-confirm-quit]")?.textContent ?? null`,
    );
  await closeWithButton(evaluate);
  const asked = await until("the quit question", question);
  if (!/session window/.test(asked))
    fail(`the quit question does not count the session window's: ${asked}`);
  if (
    !/1 job is still running/.test(asked) ||
    !/cancels the job/.test(asked) ||
    !(await evaluate(`!!document.querySelector("[data-quit-jobs='1']")`))
  )
    fail(`the quit question does not name the running job: ${asked}`);
  await mouseClick(evaluate, `[data-quit=cancel]`);
  await until(
    "the quit question gone",
    async () => (await question()) === null,
  );
  await sleep(500);
  if (app.exitCode !== null) fail("Cancel ended the app");
  if (!(await windowOpen(window.label)))
    fail("Cancel closed the session window");
  await hangRunning().catch((error) =>
    fail(`Cancel on the quit question ended the job: ${error.message}`),
  );
  step(
    "closing the main window with a live session in a session window and a running job asked once, naming both; Cancel kept every window and the job",
  );

  await closeWithButton(evaluate);
  await until("the quit question again", question);
  await mouseClick(evaluate, `[data-quit=close]`, { mayClose: true });
  await until(
    "the app ended with every window",
    () => app.exitCode !== null,
    15_000,
  );
  step("Close all ended the app, the session window with it");
  if (savedSnippets === null) rmSync(snippetsFile, { force: true });
  else writeFileSync(snippetsFile, savedSnippets);
  return started.run;
}

/**
 * What protects the engineer follows a session into its window (#86),
 * after pasteSafety (its production prod-r1 and lab-r9 open, the paste
 * confirmation preference off): the production marks, a multi-line paste
 * confirmed over the pane with the host's line delay, snippets from the
 * main window's Snippets view to the terminal used last (named first;
 * the production question and the variables asked over that pane, in
 * that window, which comes forward), a reconnect's host-key question
 * asked and answered there, and Details opening the sheet in the main
 * window. The session is docked back at the end.
 */
export async function safetyInSessionWindows({
  evaluate,
  devtools,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const CTRL = 2;
  const SHIFT = 8;
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const tabs = () =>
    evaluate(`[...document.querySelectorAll("[data-tab-bar] [role=tab]")].map((tab) => ({
      id: Number(tab.dataset.tab),
      name: tab.querySelector("[data-tab-name]")?.textContent ?? "",
    }))`);
  const press = (client, key, code, windowsVirtualKeyCode, modifiers = 0) =>
    (async () => {
      const event = { key, code, windowsVirtualKeyCode, modifiers };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        ...event,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
    })();
  const typeIn = async (client, text) => {
    for (const char of text) {
      const key =
        char === "\r"
          ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
          : { key: char };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        text: char,
        ...key,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  };
  const sessionLabels = async () => {
    const labels = [];
    for (const target of await pageTargets()) {
      const client = await connectTarget(target);
      const label = await evaluateIn(client)(
        "window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null",
      ).catch(() => null);
      client.close();
      if (label?.startsWith("session-")) labels.push(label);
    }
    return labels;
  };
  const shown = SHOWN_SESSION;

  const prod = (await tabs()).find((tab) => tab.name === "prod-r1");
  if (!prod)
    fail(`safetyInSessionWindows needs prod-r1: ${json(await tabs())}`);
  await clickOn(`[data-tab-bar] [data-tab="${prod.id}"]`);
  await until("prod-r1 shown", () =>
    exists(`.slot[data-tab="${prod.id}"][data-active]`),
  );
  const before = new Set(await sessionLabels());
  await sessionAction(evaluate, "open-in-window", shown);
  const label = await until("the new session window", async () =>
    (await sessionLabels()).find((each) => !before.has(each)),
  );
  const window = await connectWindow(label);
  const there = window.evaluate;
  await until("prod-r1 in its window", () =>
    there(`!!document.querySelector(".slot[data-active] .terminal")`),
  );

  // Its production marks: the solid line on its tab and terminal, the badge.
  const marks = await there(`(() => {
    const tab = document.querySelector("[data-window-bar] [role=tab]");
    const session = document.querySelector("${shown} .session");
    const line = session.querySelector("[data-session-line=production]");
    return {
      tab: tab?.dataset.environment,
      label: !!tab?.querySelector("[data-tab-production]"),
      badge: session.querySelector("[data-environment-badge]")?.dataset.environmentBadge,
      line: line && getComputedStyle(line).width,
      lineColor: line && getComputedStyle(line).backgroundColor,
    };
  })()`);
  if (
    marks.tab !== "production" ||
    !marks.label ||
    marks.badge !== "production" ||
    marks.line !== "3px" ||
    !/^rgb\((226, 101, 92|176, 51, 42)\)$/.test(marks.lineColor)
  )
    fail(`prod-r1 lost its production marks in its window: ${json(marks)}`);
  step(`prod-r1 kept its red line and badge in ${label}`);

  const screenThere = () => screenOf(there, shown);
  const ranThere = async (marker) =>
    new RegExp(`(^|\\n|\\$ )${marker}\\s*(\\n|$)`).test(await screenThere());
  const confirmation = () =>
    there(`(() => {
      const card = document.querySelector("${shown} [data-paste-confirm]");
      return card && {
        environment: card.dataset.pasteConfirm,
        lines: card.querySelector("[data-paste-lines]").dataset.pasteLines,
        text: card.querySelector("[data-paste-text]").textContent.replace(/\\r\\n/g, "\\n"),
      };
    })()`);
  // Blurred first: the window coming forward gives the terminal focus
  // again (focusin) even when it had it; DevTools never moves the OS focus.
  const focusThere = () =>
    there(`(() => {
      const field = document.querySelector("${shown} .terminal textarea");
      field.blur();
      field.focus();
    })()`);

  const savedClipboard = readClipboard();
  const knownHosts = join(appData, "known_hosts");
  const savedKnownHosts = readFileSync(knownHosts, "utf8");
  const snippetsFile = join(workspace, "_snippets.yaml");
  try {
    // A multi-line paste there asks there, over the pane, then goes out
    // with the folder's 400 ms between lines.
    writeClipboard("later 0 win-one\nlater 0 win-two\n");
    await focusThere();
    await press(window.devtools, "V", "KeyV", 86, CTRL | SHIFT);
    const asked = await until("the paste question in the window", confirmation);
    if (
      json(asked) !==
      json({
        environment: "production",
        lines: "2",
        text: "later 0 win-one\nlater 0 win-two\n",
      })
    )
      fail(`the paste question in the window shows ${json(asked)}`);
    if (await exists("[data-paste-confirm]"))
      fail("the paste question showed in the main window");
    const started = Date.now();
    await mouseClick(there, `${shown} [data-paste=send]`);
    await until(
      "the pasted lines run there",
      async () => (await ranThere("win-one")) && (await ranThere("win-two")),
    );
    const took = Date.now() - started;
    if (took < 400) fail(`two lines 400 ms apart arrived in ${took} ms`);
    step(
      `a multi-line paste in the session window was confirmed over its pane (production) and sent ${took} ms apart (delay 400 ms)`,
    );

    // The Snippets view names the terminal used last, in that window.
    writeFileSync(
      snippetsFile,
      'Win lines: "later 0 win-snip-1\\nlater 0 win-snip-2\\n"\nWin var: "later 0 win-{{word}}\\n"\n',
    );
    await showSideView(evaluate, "snippets");
    await until("the snippets in the panel", () =>
      exists('[data-snippet="Win var"]'),
    );
    const target = () =>
      evaluate(
        `document.querySelector("[data-snippet-target]")?.dataset.snippetTarget ?? null`,
      );
    await focusThere();
    await until(
      "the Snippets view naming prod-r1",
      async () => (await target()) === "prod-r1",
    );
    await clickOn('[data-snippet="Win lines"]');
    const snippetAsked = await until(
      "the snippet's paste question in the window",
      confirmation,
    );
    if (
      snippetAsked.environment !== "production" ||
      snippetAsked.lines !== "2" ||
      snippetAsked.text !== "later 0 win-snip-1\nlater 0 win-snip-2\n"
    )
      fail(`the snippet's question in the window shows ${json(snippetAsked)}`);
    if (await exists("[data-paste-confirm]"))
      fail("the snippet's question showed in the main window");
    // The shell asks for the focus; Windows may refuse it to a process
    // that is not in the foreground (a user typing elsewhere): said, not
    // failed.
    const forward = await until(
      "the session window forward",
      () => there("document.hasFocus()"),
      3000,
    ).catch(() => false);
    if (!forward)
      step("(Windows did not let the session window take the focus)");
    await mouseClick(there, `${shown} [data-paste=send]`);
    await until(
      "the snippet's lines run there",
      async () =>
        (await ranThere("win-snip-1")) && (await ranThere("win-snip-2")),
    );
    step(
      "the Snippets view named prod-r1 in its window; a multi-line snippet was confirmed over that pane, in that window, which was asked to come forward",
    );

    // Its variables are asked there too.
    await clickOn('[data-snippet="Win var"]');
    const variables = await until("the variables asked in the window", () =>
      there(`(() => {
        const dialog = document.querySelector("${shown} [data-snippet-variables]");
        return dialog && [...dialog.querySelectorAll("[data-variable]")].map((i) => i.dataset.variable);
      })()`),
    );
    if (json(variables) !== json(["word"]))
      fail(`the window asked for ${json(variables)}`);
    if (await exists("[data-snippet-variables]"))
      fail("the variables were asked in the main window");
    await there(`(() => {
      const form = document.querySelector("${shown} [data-snippet-variables] form");
      const input = form.querySelector("[name=variable-0]");
      input.value = "filled";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      form.requestSubmit();
    })()`);
    // One line with its line break asks on production (#113).
    await until("the filled snippet's question there", () =>
      there(`!!document.querySelector("${shown} [data-paste=send]")`),
    );
    await mouseClick(there, `${shown} [data-paste=send]`);
    await until("the filled snippet run there", () => ranThere("win-filled"));
    step(
      "a snippet's variables were asked over the pane in the session window",
    );

    // The name follows the focus back to the main window (brought to the
    // front first, as a click would: a page behind holds focus events).
    await devtools.send("Page.bringToFront");
    await evaluate(
      `document.querySelector("${shown} .terminal textarea").focus()`,
    );
    // (The main window's shown session: whichever tab took prod-r1's place.)
    const here = await evaluate(`(() => {
      const tab = document.querySelector("${shown}")?.dataset.tab;
      return document.querySelector('[data-tab-bar] [data-tab="' + tab + '"] [data-tab-name]')?.textContent ?? null;
    })()`);
    await until(
      `the Snippets view naming ${here} (the main window's) again`,
      async () => {
        const now = await target();
        if (now === here) return true;
        throw new Error(
          `${json(now)}; focus ${json(await evaluate("document.hasFocus() && document.activeElement?.className"))}`,
        );
      },
    );
    step("the snippet target followed the focus back to the main window");
    rmSync(snippetsFile);
    await showSideView(evaluate, "hosts");

    // A reconnect there asks about the host key there (it was forgotten).
    writeFileSync(knownHosts, "");
    await focusThere();
    await typeIn(window.devtools, "drop\r");
    await until("the session closed there", () =>
      there(`!!document.querySelector("${shown} [data-session-ended]")`),
    );
    await focusThere();
    await press(window.devtools, "Enter", "Enter", 13);
    await until("the host-key question in the window", () =>
      there(`(() => {
        const card = document.querySelector("${shown} [data-host-key=first-use]");
        return !!card && !card.querySelector("button:disabled");
      })()`),
    );
    if (await exists("[data-host-key]"))
      fail("the host-key question showed in the main window");
    await mouseClick(there, `[data-decision=trustOnce]`);
    await until("reconnected there", () =>
      there(`!!document.querySelector("[data-tab-state=connected]")`),
    );
    step(
      "a reconnect in the session window asked about the host key there, and connected once answered",
    );
    if (screenshot) await screenshot("session-window-safety");

    // Details from its header opens the sheet in the main window.
    await sessionAction(there, "details", shown);
    await until("the details sheet in the main window", () =>
      exists("[data-side-view=hosts] [data-details-sheet]"),
    );
    const selected = await evaluate(
      `document.querySelector("nav [data-item][aria-pressed=true], nav [data-item].selected")?.dataset.host ?? null`,
    );
    if (selected !== null && selected !== "Prod/prod-r1.yaml")
      fail(`Details selected ${json(selected)}`);
    step(
      "Details on the session window's header opened the sheet in the main window",
    );

    // Joining the group there asks the production question there (#87).
    await sessionAction(there, "multi-send", shown);
    const joinAsked = await until(
      "the join question in the session window",
      () =>
        there(`(() => {
        const question = document.querySelector("[data-confirm-join]");
        return question && [...question.querySelectorAll("[data-join-production]")].map((each) => each.dataset.joinProduction);
      })()`),
    );
    if (json(joinAsked) !== json(["prod-r1"]))
      fail(`the join question named ${json(joinAsked)}`);
    if (await exists("[data-confirm-join]"))
      fail("the join question was asked in the main window");
    await mouseClick(there, `[data-join=cancel]`);
    await sleep(300);
    if (await there(`!!document.querySelector("[data-multi-send-bar]")`))
      fail("prod-r1 joined though the question was cancelled");
    await sessionAction(there, "multi-send", shown);
    await until("the join question again", () =>
      there(`!!document.querySelector("[data-confirm-join]")`),
    );
    await mouseClick(there, `[data-join=join]`);
    await until("prod-r1 in the group", () =>
      there(
        `document.querySelector("[data-multi-send-bar]")?.dataset.groupSize === "1"`,
      ),
    );
    await sessionAction(there, "multi-send", shown);
    await until(
      "prod-r1 out of the group",
      async () =>
        !(await there(`!!document.querySelector("[data-multi-send-bar]")`)),
    );
    step(
      "joining the group in the session window asked the production question there; Cancel kept it out, Add to group put it in",
    );
  } finally {
    writeClipboard(savedClipboard);
    writeFileSync(knownHosts, savedKnownHosts);
    rmSync(snippetsFile, { force: true });
  }

  // Back to the main window, as it came.
  await sessionAction(there, "dock", shown);
  window.devtools.close();
  await until(`${label} closed`, async () => !(await windowOpen(label)));
}

/** What `sessionWindows` and `severalInAWindow` do to the sessions and their
 * windows: `main` types in the main window, the others take the page to act on. */
function sessionWindowTools({ evaluate, devtools }) {
  const json = (value) => JSON.stringify(value);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const CTRL = 2;
  const SHIFT = 8;
  const keysOn = (client) => ({
    async press(key, code, windowsVirtualKeyCode, modifiers = 0) {
      const event = { key, code, windowsVirtualKeyCode, modifiers };
      await client.send("Input.dispatchKeyEvent", {
        type: "keyDown",
        ...event,
      });
      await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
    },
    async type(text) {
      for (const char of text) {
        const key =
          char === "\r"
            ? { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 }
            : { key: char };
        await client.send("Input.dispatchKeyEvent", {
          type: "keyDown",
          text: char,
          ...key,
        });
        await client.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
      }
    },
  });
  const main = keysOn(devtools);
  const moveShortcut = (keys) => keys.press("N", "KeyN", 78, CTRL | SHIFT);
  const tabs = () =>
    evaluate(`[...document.querySelectorAll("[role=tab]")].map((tab) => ({
      id: Number(tab.dataset.tab),
      state: tab.dataset.tabState,
      member: tab.dataset.multiSend ?? null,
      name: tab.querySelector("[data-tab-name]")?.textContent ?? "",
    }))`);
  const slot = (tab) => `.slot[data-tab="${tab}"]`;
  const shown = SHOWN_SESSION;
  const show = async (tab) => {
    await clickOn(`[data-tab="${tab}"]`);
    await until(`tab ${tab} shown`, () => exists(`${slot(tab)}[data-active]`));
  };
  const focusTerminal = (target, selector) =>
    target(
      `document.querySelector(${json(`${selector} .terminal textarea`)}).focus()`,
    );
  /** Every line of the terminal's normal buffer (scrollback and screen). */
  const lines = (target, selector) =>
    target(`(() => {
      const terminal = document.querySelector(${json(`${selector} .terminal`)})?.xterm;
      if (!terminal) return [];
      const buffer = terminal.buffer.normal;
      const lines = [];
      for (let y = 0; y < buffer.length; y++)
        lines.push(buffer.getLine(y)?.translateToString(true) ?? "");
      return lines;
    })()`);
  const ran = async (target, selector, word) =>
    new RegExp(`\\$ ${word}\\s*(\\n|$)`).test(await screenOf(target, selector));
  const ranAnywhere = async (target, selector, word) =>
    (await lines(target, selector)).some((line) =>
      new RegExp(`\\$ ${word}\\s*$`).test(line),
    );
  /** What the session's header, border and terminal show. */
  const looks = (target, selector) =>
    target(`(() => {
      const session = document.querySelector(${json(`${selector} .session`)});
      const header = session?.querySelector("[data-session-header]");
      const terminal = session?.querySelector(".terminal")?.xterm;
      const buffer = terminal?.buffer.normal;
      let red = null;
      for (let y = (buffer?.length ?? 0) - 1; y >= 0 && !red; y--) {
        const line = buffer.getLine(y);
        const at = line?.translateToString(true).indexOf("down up") ?? -1;
        if (at < 0) continue;
        const cell = line.getCell(at);
        red = { palette: cell.isFgPalette(), color: cell.getFgColor(), bold: cell.isBold() };
      }
      return header && {
        title: header.querySelector(".title")?.textContent,
        protocol: header.querySelector("[data-session-protocol]")?.dataset.sessionProtocol ?? null,
        environment: session.dataset.sessionEnvironment,
        red,
        size: { cols: terminal.cols, rows: terminal.rows },
      };
    })()`);
  const modes = (target, selector) =>
    target(`(() => {
      const terminal = document.querySelector(${json(`${selector} .terminal`)})?.xterm;
      if (!terminal) return null;
      const modes = terminal.modes;
      return {
        buffer: terminal.buffer.active.type,
        bracketedPaste: modes.bracketedPasteMode,
        applicationCursor: modes.applicationCursorKeysMode,
        mouse: modes.mouseTrackingMode,
        encoding: terminal._core?.coreMouseService?.activeEncoding ?? null,
        screen: terminal.buffer.active.getLine(0)?.translateToString(true) ?? "",
      };
    })()`);
  const openWindow = async (label) => {
    const window = await connectWindow(label);
    await until(`the session in ${label}`, () =>
      window.evaluate(
        `!!document.querySelector(".slot[data-active] .terminal")`,
      ),
    );
    return window;
  };
  const gone = (label) =>
    until(`${label} closed`, async () => !(await windowOpen(label)));
  return {
    json,
    clickOn,
    exists,
    CTRL,
    SHIFT,
    keysOn,
    main,
    moveShortcut,
    tabs,
    slot,
    shown,
    show,
    focusTerminal,
    lines,
    ran,
    ranAnywhere,
    looks,
    modes,
    openWindow,
    gone,
  };
}

/**
 * Session windows (#84), on the sessions `multiSend` leaves (three, put
 * in the group again here). A member moved to a window of its own (from
 * its menu) keeps its header, colours and size there, and stays in the
 * group (#87): typing in it reaches the members in the main window and
 * the other way round, a two-line group paste there is asked once there
 * and arrives whole, once, in each member, and leaving, joining and
 * ending the group there show in both windows. Dock back returns it. Moved
 * again by the shortcut while a numbered listing arrives, the listing is
 * unbroken; a full-screen program's modes survive Dock back. A question
 * open stops a move. A closed session moves and reconnects there; a
 * reloaded session window takes its session again, saying what was lost;
 * closing the window docks the session back.
 */
export async function sessionWindows({ evaluate, devtools, screenshot, step }) {
  const {
    json,
    clickOn,
    exists,
    CTRL,
    SHIFT,
    keysOn,
    main,
    moveShortcut,
    tabs,
    slot,
    shown,
    show,
    focusTerminal,
    lines,
    ran,
    ranAnywhere,
    looks,
    modes,
    openWindow,
    gone,
  } = sessionWindowTools({ evaluate, devtools });
  // The moving session's tab here, if any: the main window keeps only
  // the other two members' tabs meanwhile.
  const movingTab = async () =>
    (await tabs()).find((tab) => !known.has(tab.id));
  const groupSizes = () =>
    evaluate(
      `[...document.querySelectorAll("[data-multi-send-bar]")].map((bar) => bar.dataset.groupSize)`,
    );

  // Three members, as multiSend left them, in the group again; the one
  // to move printed colours first (alone).
  const sessionTabs = (await tabs()).filter((tab) => tab.state);
  const [a, b, c] = sessionTabs.map((tab) => tab.id);
  if (c === undefined) fail("sessionWindows needs three open sessions");
  // Tabs seen before the moves: a session coming back gets a new one.
  const known = new Set((await tabs()).map((tab) => tab.id));
  const members = async () =>
    (await tabs()).filter((tab) => [a, b, c].includes(tab.id) && tab.member);
  // The tab that moves has a name of its own (#106): it goes to the window
  // with its session, and back.
  await mouseClick(evaluate, `[data-tab="${b}"] [data-tab-name]`, {
    double: true,
  });
  await until("the name field of the tab that moves", () =>
    evaluate(`!!document.querySelector("[data-tab-rename]")`),
  );
  await main.type("moved-1\r");
  await until(
    "the tab that moves renamed",
    async () => (await tabs()).find((tab) => tab.id === b)?.name === "moved-1",
  );
  const name = (await tabs()).find((tab) => tab.id === b).name;
  await show(b);
  await focusTerminal(evaluate, slot(b));
  await main.type("colors\r");
  await until("the colours printed", async () =>
    (await screenOf(evaluate, slot(b))).includes("down up"),
  );
  for (const tab of [a, b, c]) {
    await show(tab);
    await sessionAction(evaluate, "multi-send", slot(tab));
  }
  await until(
    `three members (tabs: ${JSON.stringify(await tabs())})`,
    async () => (await members()).length === 3,
  );
  await show(b);
  const before = await looks(evaluate, slot(b));

  // From the session's menu, a member: its tab closes here.
  await sessionAction(evaluate, "open-in-window", slot(b));
  let window = await openWindow("session-1");
  if (await movingTab()) fail("the moved session's tab is still here");
  for (const selector of [
    "[data-window-bar] [role=tab]",
    "[data-session-header]",
    "[data-status-line] [data-status-size]",
    "[data-window-controls]",
  ]) {
    if (!(await window.evaluate(`!!document.querySelector(${json(selector)})`)))
      fail(`the session window lacks ${selector}`);
  }
  for (const selector of [
    "[data-rail]",
    "[data-side-view]",
    "[data-welcome]",
    "[data-new-tab]",
    "[data-join-pane]",
  ]) {
    if (await window.evaluate(`!!document.querySelector(${json(selector)})`))
      fail(`the session window shows ${selector}`);
  }
  const title = await window.evaluate("document.title");
  if (!title.startsWith(name))
    fail(`the session window's title is ${json(title)}`);
  // A name the user gave the tab goes with its session (#106).
  const windowTabName = await window.evaluate(
    `document.querySelector("[data-window-bar] [data-tab-name]")?.textContent.trim() ?? null`,
  );
  if (windowTabName !== name)
    fail(
      `the session window's tab is ${json(windowTabName)}, not ${json(name)}`,
    );
  const after = await looks(window.evaluate, shown);
  const { size: sizeBefore, ...restBefore } = before;
  const { size: sizeAfter, ...restAfter } = after;
  if (json(restAfter) !== json(restBefore) || !after.red?.palette)
    fail(`the session moved as ${json(after)}, was ${json(before)}`);
  step(
    `Open in window moved it to "${title}": its tab, header, terminal and status line, no rail or views, the same header and colours`,
  );
  if (json(sizeAfter) !== json(sizeBefore))
    step(
      `(the screen did not allow ${json(sizeBefore)}: the terminal is ${json(sizeAfter)})`,
    );
  await checkContrast(window.evaluate, "session window");
  await checkOwnFrame(window.evaluate, "the session window");
  {
    const least = await narrowFrame(
      window.evaluate,
      "a session window with one pane",
      420,
    );
    step(
      `at its narrowest (${least} px) with one pane, the session window's three buttons stayed whole inside it at its top right, over nothing, beside an empty part that drags it, and Maximize and Restore answered`,
    );
  }

  // It stays in the group (#87): every member, in both windows, counts
  // three.
  const windowSizes = () =>
    window.evaluate(
      `[...document.querySelectorAll("[data-multi-send-bar]")].map((bar) => bar.dataset.groupSize)`,
    );
  const sizesAre = (description, inMain, inWindow) =>
    until(description, async () => {
      const here = await groupSizes();
      const there = await windowSizes();
      return (
        json(here) === json(inMain) && json(there) === json(inWindow) && true
      );
    }).catch(async (error) =>
      fail(
        `${error.message}: main ${json(await groupSizes())}, window ${json(await windowSizes())}`,
      ),
    );
  await sizesAre("the group of three in both windows", ["3", "3"], ["3"]);
  if (
    !(await window.evaluate(
      `!!document.querySelector("[data-tab][data-multi-send]")`,
    ))
  )
    fail("the moved member's tab has no multi-send marker");
  step(
    "the member that moved stayed in the group: its window and the main window show Multi-send 3",
  );
  // The status line of every window says it, and the list is the same
  // (#117).
  const statusIn = (target) =>
    target.evaluate(
      `document.querySelector("[data-status-group]")?.textContent.trim() ?? null`,
    );
  for (const [where, target] of [
    ["the main window", { evaluate }],
    ["the session window", window],
  ]) {
    await until(`${where}'s status line says the group`, async () =>
      /^Multi-send: 3 sessions, 0 production$/.test(
        (await statusIn(target)) ?? "",
      ),
    );
  }
  step(
    "the status line of the main window and of the session window both say Multi-send: 3 sessions, 0 production",
  );

  // Typing in it reaches the members in the main window, without a click.
  const keys = keysOn(window.devtools);
  await until("the session window's terminal focused", () =>
    window.evaluate(
      `document.hasFocus() && !!document.activeElement?.closest(".terminal")`,
    ),
  );
  await keys.type("winmoved\r");
  await until("the typing echoed in the session window", () =>
    ran(window.evaluate, shown, "winmoved"),
  );
  for (const tab of [a, c]) {
    await show(tab);
    await until(`the typing in member ${tab} of the main window`, () =>
      ranAnywhere(evaluate, slot(tab), "winmoved"),
    );
  }
  // And typing in the main window reaches the session window's member.
  await focusTerminal(evaluate, slot(c));
  await main.type("frommain\r");
  await until("the main window's typing in the session window", () =>
    ranAnywhere(window.evaluate, shown, "frommain"),
  );
  step(
    "typing in a member in either window reached the members in the other window",
  );
  if (screenshot) await screenshot("session-window");

  // A two-line paste there: asked once, there, naming every member;
  // each gets both lines once.
  const countOf = async (target, selector, word) =>
    (await lines(target, selector)).filter((line) =>
      new RegExp(`\\$ ${word}\\s*$`).test(line),
    ).length;
  const pastedClipboard = readClipboard();
  try {
    writeClipboard("grpone\ngrptwo\n");
    await focusTerminal(window.evaluate, shown);
    await keys.press("V", "KeyV", 86, CTRL | SHIFT);
    const question = await until("the group paste question there", () =>
      window.evaluate(`(() => {
        const question = document.querySelector(".slot[data-active] [data-paste-confirm]");
        return question && {
          members: question.dataset.pasteMembers,
          names: [...question.querySelectorAll("[data-paste-member]")].map((member) => member.dataset.pasteMember),
        };
      })()`),
    );
    if (question.members !== "3")
      fail(`the group paste question named ${json(question)}`);
    if (await exists("[data-paste-confirm]"))
      fail("the group paste was asked in the main window too");
    await mouseClick(window.evaluate, `[data-paste=send]`);
    const targets = [
      [window.evaluate, shown, "the session window's member"],
      [evaluate, slot(a), `member ${a}`],
      [evaluate, slot(c), `member ${c}`],
    ];
    for (const [target, selector, where] of targets) {
      if (selector !== shown) await show(Number(/\d+/.exec(selector)[0]));
      await until(
        `the paste whole in ${where}`,
        async () => (await countOf(target, selector, "grptwo")) >= 1,
      );
    }
    await sleep(500);
    for (const [target, selector, where] of targets) {
      const once = [
        await countOf(target, selector, "grpone"),
        await countOf(target, selector, "grptwo"),
      ];
      if (json(once) !== json([1, 1]))
        fail(`${where} got the paste's lines ${json(once)} times`);
    }
  } finally {
    writeClipboard(pastedClipboard);
  }
  step(
    "a two-line paste in the session window was asked once there, naming 3 members, and arrived whole, once, in each member of both windows",
  );

  // From the main window: a cancelled paste reaches nobody; a confirmed
  // one reaches the session window's member once.
  const fromMain = readClipboard();
  try {
    writeClipboard("grpnone\ngrpnone2\n");
    await show(c);
    await focusTerminal(evaluate, slot(c));
    await main.press("V", "KeyV", 86, CTRL | SHIFT);
    const asked = await until(
      "the group paste question in the main window",
      () =>
        evaluate(
          `document.querySelector(${json(`${slot(c)} [data-paste-confirm]`)})?.dataset.pasteMembers ?? null`,
        ),
    );
    if (asked !== "3")
      fail(`the main window's question named ${asked} members`);
    if (
      await window.evaluate(`!!document.querySelector("[data-paste-confirm]")`)
    )
      fail("the main window's group paste was asked in the session window too");
    await clickOn(`${slot(c)} [data-paste=cancel]`);
    await sleep(800);
    for (const [target, selector, where] of [
      [window.evaluate, shown, "the session window's member"],
      [evaluate, slot(c), `member ${c}`],
    ]) {
      if ((await countOf(target, selector, "grpnone")) > 0)
        fail(`a cancelled group paste reached ${where}`);
    }
    writeClipboard("grpmain\ngrpmain2\n");
    await focusTerminal(evaluate, slot(c));
    await main.press("V", "KeyV", 86, CTRL | SHIFT);
    await until("the second group paste question", () =>
      exists(`${slot(c)} [data-paste-confirm]`),
    );
    await clickOn(`${slot(c)} [data-paste=send]`);
    await until(
      "the main window's paste in the session window",
      async () => (await countOf(window.evaluate, shown, "grpmain2")) >= 1,
    );
    await sleep(500);
    const once = [
      await countOf(window.evaluate, shown, "grpmain"),
      await countOf(window.evaluate, shown, "grpmain2"),
      await countOf(window.evaluate, shown, "grpnone"),
    ];
    if (json(once) !== json([1, 1, 0]))
      fail(`the session window's member got ${json(once)}`);
  } finally {
    writeClipboard(fromMain);
  }
  step(
    "from the main window, a cancelled group paste reached nobody, and a confirmed one reached the session window's member once",
  );

  // Leave, join and end the group from the session window.
  await sessionAction(window.evaluate, "multi-send", shown);
  await sizesAre("the group of two after leaving there", ["2", "2"], []);
  await sessionAction(window.evaluate, "multi-send", shown);
  await sizesAre("the group of three after joining there", ["3", "3"], ["3"]);
  await sessionAction(window.evaluate, "end-group", shown);
  await sizesAre("no group after ending it there", [], []);
  if ((await members()).length > 0)
    fail(`the main window still shows members: ${json(await members())}`);
  step(
    "leaving, joining and ending the group in the session window showed in both windows",
  );

  // Dock back from its menu: a tab here, the window gone.
  await sessionAction(window.evaluate, "dock", shown);
  window.devtools.close();
  await gone("session-1");
  let back = await until("the session back in the main window", () =>
    movingTab(),
  );
  await show(back.id);
  if (!(await ranAnywhere(evaluate, slot(back.id), "winmoved")))
    fail("Dock back lost the scrollback");
  // A line typed while the docked session is still opening reaches the
  // device whole and in order: the keys wait for the session and then go
  // one call at a time (#220; a key each, unordered, once reached the
  // device as `l0i0n0es`). Whether this typing falls in the opening or just
  // after it, what the device got must be the whole line.
  await focusTerminal(evaluate, slot(back.id));
  await main.type("lines 12\r");
  // The shortcut below moves the session only when the pane says it may
  // (`moveRefusal`: not while it is connecting, a question is open, ...);
  // a refused one gives no sign. (The step once failed at random with "the
  // window session-2" never coming; the picture showed keys typed while the
  // session opened arriving out of order, `l0i0n0es`: the cause was #220,
  // not this refusal.) So wait for the state the app asks for.
  await until(
    "the docked session connected",
    async () =>
      (await tabs()).find((tab) => tab.id === back.id)?.state === "connected",
  );
  await until("the line typed while it opened, whole", async () =>
    (await lines(evaluate, slot(back.id))).includes("line 12"),
  );
  const typedWhileOpening = (await lines(evaluate, slot(back.id)))
    .map((line) => /^line (\d+)$/.exec(line))
    .filter(Boolean)
    .map((match) => Number(match[1]));
  const typedRun = typedWhileOpening.slice(typedWhileOpening.lastIndexOf(1));
  if (typedRun.length !== 12 || typedRun.some((n, index) => n !== index + 1))
    fail(
      `a line typed while the session opened did not arrive whole: ${JSON.stringify(typedRun)}`,
    );
  step("Dock back returned it to a tab here, with its scrollback");
  if ((await tabs()).find((tab) => tab.id === back.id)?.name !== name)
    fail(`Dock back lost the tab's name ${json(name)}`);
  step(
    "the name the user gave the tab went to the window with its session and came back",
  );

  // By the shortcut, while a listing arrives: unbroken in the window.
  await focusTerminal(evaluate, slot(back.id));
  // The shortcut goes to what has the keyboard: wait until it is this
  // terminal, as the key would otherwise go nowhere (#73).
  await until("the terminal focused", () =>
    evaluate(
      `document.activeElement === document.querySelector(${json(`${slot(back.id)} .terminal textarea`)})`,
    ),
  );
  await main.type("lines 9000\r");
  await moveShortcut(main);
  window = await openWindow("session-2");
  await until("the whole listing in the session window", async () =>
    (await lines(window.evaluate, shown)).includes("line 9000"),
  );
  const listed = (await lines(window.evaluate, shown))
    .map((line) => /^line (\d+)$/.exec(line))
    .filter(Boolean)
    .map((match) => Number(match[1]));
  const run = listed.slice(listed.lastIndexOf(1));
  if (run.length !== 9000 || run.some((n, index) => n !== index + 1))
    fail(
      `the listing moved mid-output is broken: ${run.length} lines, ${run[0]} to ${run.at(-1)}`,
    );
  step("a 9,000-line listing moved by Ctrl+Shift+N arrived once and in order");

  // A full-screen program moves back with its screen and modes.
  const moved = keysOn(window.devtools);
  await moved.type("mouse on\r");
  await moved.type("program\r");
  const held = await until("the program on screen", async () => {
    const now = await modes(window.evaluate, shown);
    return now?.buffer === "alternate" && now.bracketedPaste && now;
  });
  await moveShortcut(moved);
  window.devtools.close();
  await gone("session-2");
  back = await until("the session docked back", () => movingTab());
  await show(back.id);
  const kept = await until("the program's screen here", async () => {
    const now = await modes(evaluate, slot(back.id));
    return now?.screen.includes("full screen program") && now;
  });
  for (const key of [
    "buffer",
    "bracketedPaste",
    "applicationCursor",
    "mouse",
    "encoding",
  ]) {
    if (kept[key] !== held[key])
      fail(`docking back lost ${key}: ${json(kept)} after ${json(held)}`);
  }
  await focusTerminal(evaluate, slot(back.id));
  await main.type("program off\r");
  await main.type("mouse off\r");
  await until(
    "the main screen again",
    async () => (await modes(evaluate, slot(back.id)))?.buffer === "normal",
  );
  if (!(await lines(evaluate, slot(back.id))).includes("line 9000"))
    fail("docking back lost the listing");
  step(
    "Dock back (Ctrl+Shift+N) kept the program's alternate screen, bracketed paste, cursor keys and mouse reporting, and the scrollback",
  );

  // Not while a question is open: a multi-line paste waits for its yes.
  const savedClipboard = readClipboard();
  try {
    writeClipboard("show clock\nshow version\n");
    await focusTerminal(evaluate, slot(back.id));
    await main.press("V", "KeyV", 86, CTRL | SHIFT);
    await until("the paste question", () =>
      exists(`${slot(back.id)} [data-paste-confirm]`),
    );
    const menu = `${slot(back.id)} [data-session-menu]`;
    await clickOn(menu);
    const refused = await until("the menu's Open in window", () =>
      evaluate(`(() => {
        const entry = document.querySelector("[data-session-actions] [data-session-action=open-in-window]");
        return entry && { disabled: entry.ariaDisabled === "true", title: entry.title };
      })()`),
    );
    await clickOn(menu);
    if (!refused.disabled || !/question/.test(refused.title))
      fail(`Open in window was offered with a question open: ${json(refused)}`);
    await moveShortcut(main);
    await sleep(500);
    if (await windowOpen("session-3"))
      fail("the shortcut moved a session with a question open");
    await clickOn(`${slot(back.id)} [data-paste=cancel]`);
  } finally {
    writeClipboard(savedClipboard);
  }
  step(
    "with a paste question open, Open in window was disabled, saying why, and the shortcut did nothing",
  );

  // A closed session moves, and reconnects there with Enter.
  await focusTerminal(evaluate, slot(back.id));
  await main.type("exit\r");
  await until("the session closed", async () =>
    (await tabs()).some(
      (tab) => tab.id === back.id && tab.state === "disconnected",
    ),
  );
  await moveShortcut(main);
  window = await openWindow("session-3");
  await until("the closed session in its window", () =>
    window.evaluate(
      `!!document.querySelector("[data-tab-state=disconnected]") && !!document.querySelector("[data-session-ended]")`,
    ),
  );
  await keysOn(window.devtools).press("Enter", "Enter", 13);
  await until("reconnected in the session window", () =>
    window.evaluate(`!!document.querySelector("[data-tab-state=connected]")`),
  );
  step("a closed session moved, and Enter reconnected it in its window");

  // A reload keeps the session, saying its earlier output was lost.
  await reloadPage(window);
  window.devtools.close();
  window = await openWindow("session-3");
  await until("the lost-output line", async () =>
    (await screenOf(window.evaluate, shown)).includes(
      "earlier output was lost",
    ),
  );
  await focusTerminal(window.evaluate, shown);
  await keysOn(window.devtools).type("reloaded\r");
  // (Its prompt went with the lost output: the echo has none before it.)
  const echoed = async (target, selector) =>
    (await lines(target, selector)).some((line) => /^reloaded\s*$/.test(line));
  await until("typing after the reload", () =>
    echoed(window.evaluate, shown),
  ).catch(async (error) => {
    const seen = await window.evaluate(`({
      status: document.querySelector("[role=status]")?.textContent ?? null,
      error: document.querySelector("[data-session-window-error]")?.textContent ?? null,
      focus: document.hasFocus(),
      active: document.activeElement?.className ?? null,
    })`);
    fail(
      `${error.message}; window ${json(seen)}; screen ${json(await screenOf(window.evaluate, shown))}`,
    );
  });
  step(
    "a reloaded session window took its session again, connected, saying earlier output was lost",
  );

  // Its Close button asks (#88): Dock back returns the session.
  await mouseClick(window.evaluate, `[data-window-control=close]`, {
    mayClose: true,
  });
  await until("the close question", () =>
    window.evaluate(`!!document.querySelector("[data-confirm-close-window]")`),
  );
  await mouseClick(window.evaluate, `[data-close-window=dock]`, {
    mayClose: true,
  });
  window.devtools.close();
  await gone("session-3");
  // Connecting until its terminal has attached: then connected.
  back = await until(
    "the session docked back on close, connected",
    async () => {
      const tab = await movingTab();
      return tab?.state === "connected" && tab;
    },
  ).catch(async (error) =>
    fail(
      `${error.message}: closing the window left ${JSON.stringify(await movingTab())}`,
    ),
  );
  await show(back.id);
  if (!(await echoed(evaluate, slot(back.id))))
    fail("closing the window lost the session's scrollback");
  step(
    "closing the session window asked, and Dock back returned its session, with its scrollback",
  );
  // The group as multiSend left it: ended (in the session window, above).
}

/**
 * Several sessions in one session window (#85): moved in from the main
 * window and from another session window (which then closes), the tab
 * shortcuts on that window's tabs only, Duplicate there, a split with
 * typing in each pane, search, copy, paste and highlighting there, zoom
 * and theme from the main window, the title following the active tab,
 * and Dock all back. `windows`: the numbers of the two session windows it
 * opens (4 and 5 after those sessionWindows used, session-1 to -3; 1 and 2
 * in a run without it).
 */
export async function severalInAWindow({
  windows: [first, second],
  evaluate,
  devtools,
  step,
  screenshot,
}) {
  const {
    tabs,
    slot,
    show,
    keysOn,
    main,
    focusTerminal,
    lines,
    ran,
    ranAnywhere,
    openWindow,
    gone,
  } = sessionWindowTools({ evaluate, devtools });
  const json = (value) => JSON.stringify(value);
  const CTRL = 2;
  const SHIFT = 8;
  const connected = (await tabs()).filter((tab) => tab.state === "connected");
  if (connected.length < 3)
    fail(`severalInAWindow needs three connected sessions: ${json(connected)}`);
  const [x, y, z] = connected;
  const known = new Set((await tabs()).map((tab) => tab.id));
  const windowTabs = (window) =>
    window.evaluate(`[...document.querySelectorAll("[role=tab]")].map((tab) => ({
      id: Number(tab.dataset.tab),
      state: tab.dataset.tabState,
      name: tab.querySelector("[data-tab-name]")?.textContent ?? "",
    }))`);
  const shownTab = (target) =>
    target(
      `Number(document.querySelector("${SHOWN_SESSION}")?.dataset.tab ?? -1)`,
    );
  const titleOf = (window) => window.evaluate("document.title");

  // A new window from the main window, then a second session into it.
  await show(x.id);
  await sessionAction(evaluate, "open-in-window", slot(x.id));
  const window = await openWindow(`session-${first}`);
  await show(y.id);
  await sessionAction(evaluate, `open-in-window-${first}`, slot(y.id));
  await until("two tabs in the session window", async () => {
    const shown = await windowTabs(window);
    return (
      shown.length === 2 && shown.every((tab) => tab.state === "connected")
    );
  });
  if ((await tabs()).some((tab) => tab.id === x.id || tab.id === y.id))
    fail("the moved sessions' tabs are still in the main window");
  await until(`the title naming ${y.name}`, async () =>
    (await titleOf(window)).startsWith(y.name),
  );
  step(
    "Open in window offered the open session window, and moving into it added a tab there, titled after it",
  );

  // From another session window: that window, emptied, closes.
  await show(z.id);
  await sessionAction(evaluate, "open-in-window", slot(z.id));
  const other = await openWindow(`session-${second}`);
  await sessionAction(other.evaluate, `open-in-window-${first}`);
  await gone(`session-${second}`);
  await until(
    "three tabs in the first session window",
    async () => (await windowTabs(window)).length === 3,
  );
  // In the order they came (each at the end of the active pane).
  const [xTab, yTab] = (await windowTabs(window)).map((tab) => tab.id);
  const xSlot = `.slot[data-tab="${xTab}"]`;
  const ySlot = `.slot[data-tab="${yTab}"]`;
  step(
    "a session moved from one session window into another; the emptied window closed itself",
  );

  // Tab shortcuts act on this window's tabs only.
  const keys = keysOn(window.devtools);
  const mainShown = await shownTab(evaluate);
  const before = await shownTab(window.evaluate);
  await focusTerminal(window.evaluate, SHOWN_SESSION);
  await keys.press("Tab", "Tab", 9, CTRL);
  await until("the next tab in the session window", async () => {
    const now = await shownTab(window.evaluate);
    return now !== before && now !== -1;
  });
  if ((await shownTab(evaluate)) !== mainShown)
    fail("Ctrl+Tab in the session window changed the main window's tab");
  const order = async () => (await windowTabs(window)).map((tab) => tab.id);
  const orderBefore = await order();
  await keys.press("PageDown", "PageDown", 34, CTRL | SHIFT);
  await until(
    "the tab moved right (it is the first)",
    async () => json(await order()) !== json(orderBefore),
  );
  await keys.press("PageUp", "PageUp", 33, CTRL | SHIFT);
  await until(
    "the tab moved back",
    async () => json(await order()) === json(orderBefore),
  );
  await until("the title following the active tab", async () => {
    const tab = await shownTab(window.evaluate);
    const name = (await windowTabs(window)).find(
      (each) => each.id === tab,
    )?.name;
    return !!name && (await titleOf(window)).startsWith(name);
  });
  step(
    "Ctrl+Tab and Ctrl+Shift+PageUp/PageDown acted on the session window's tabs only; its title followed the active tab",
  );

  // Duplicate opens beside the original, in this window.
  await sessionAction(window.evaluate, "duplicate", xSlot);
  const duplicated = await until(
    "the duplicate connected beside it",
    async () => {
      const shown = await windowTabs(window);
      const at = shown.findIndex((tab) => tab.id === xTab);
      const next = shown[at + 1];
      return (
        shown.length === 4 &&
        next &&
        !orderBefore.includes(next.id) &&
        next.name === x.name &&
        next.state === "connected" &&
        next
      );
    },
  );
  await mouseClick(
    window.evaluate,
    `[data-tab="${duplicated.id}"] [data-tab-close]`,
  );
  await until("the close question", () =>
    window.evaluate(`!!document.querySelector("[data-confirm=close]")`),
  );
  await mouseClick(window.evaluate, `[data-confirm=close]`);
  await until(
    "three tabs again",
    async () => (await windowTabs(window)).length === 3,
  );
  step("Duplicate in the session window opened beside the original there");

  // Split: x and y side by side, each typing to its own device.
  await mouseClick(window.evaluate, `[data-tab="${xTab}"]`);
  await until("x shown", () =>
    window.evaluate(`!!document.querySelector('${xSlot}[data-active]')`),
  );
  await paneTool(
    window.evaluate,
    `document.querySelector('[data-tab="${xTab}"]').closest("[data-tab-bar]")`,
    "split-right",
    "the session window's pane",
  );
  await until("two panes", () =>
    window.evaluate(`document.querySelectorAll("[data-tab-bar]").length === 2`),
  );
  // At its narrowest, two panes side by side (#120).
  {
    const least = await narrowFrame(
      window.evaluate,
      "a session window with two panes side by side",
      420,
    );
    step(
      `at its narrowest (${least} px) with two panes side by side, a session window's three buttons stayed whole inside it at its top right, over nothing, beside an empty part that drags it, and Maximize and Restore answered`,
    );
  }
  // Narrow, it folds its top-right pane's tools too (#100): no new tab or
  // multi-send there.
  {
    const { windowId, bounds } = await window.devtools.send(
      "Browser.getWindowForTarget",
    );
    await window.devtools.send("Browser.setWindowBounds", {
      windowId,
      bounds: { width: 560, height: bounds.height },
    });
    const topRight = `document.querySelector(".bar.framed")`;
    await until("the narrow session window's tools folded", () =>
      window.evaluate(
        `!!(${topRight})?.querySelector("[data-pane-tools-more]")`,
      ),
    );
    const narrow = await foldedToolEntries(
      window.evaluate,
      topRight,
      "the narrow session window",
    );
    if (
      JSON.stringify(narrow) !==
      JSON.stringify(["split-right", "split-down", "close-pane"])
    )
      fail(`the session window's folded actions: ${JSON.stringify(narrow)}`);
    // Wide, they come back; then the window's own size again.
    await window.devtools.send("Browser.setWindowBounds", {
      windowId,
      bounds: { width: 1200, height: bounds.height },
    });
    await until(
      "the session window's tools back",
      async () =>
        !(await window.evaluate(
          `!!document.querySelector("[data-pane-tools-more]")`,
        )),
    );
    await reachable(window.evaluate, ".bar.framed [data-split=down]");
    await window.devtools.send("Browser.setWindowBounds", {
      windowId,
      bounds: { width: bounds.width, height: bounds.height },
    });
    step(
      "a narrow session window folded its top-right pane's tools into a menu (split right and down, close pane); at 1200 px they were back in the bar",
    );
  }
  const visible = (selector) =>
    window.evaluate(
      `(() => { const slot = document.querySelector('${selector}'); return !!slot && !slot.hidden; })()`,
    );
  const tail = async (slot) =>
    (await lines(window.evaluate, slot)).filter(Boolean).slice(-3);
  /** The tab whose slot has the keys (or the element's tag). */
  const keysWith = () =>
    window.evaluate(
      `document.activeElement?.closest(".slot")?.dataset.tab ?? document.activeElement?.tagName ?? null`,
    );
  const activeTab = () =>
    window.evaluate(
      `document.querySelector(${json(SHOWN_SESSION)})?.dataset.tab ?? null`,
    );
  /** Where the typed lines went and who has the keys, for a failure. */
  const whereTyped = async () =>
    `x (tab ${xTab}) ends ${json(await tail(xSlot))}; y (tab ${yTab}) ends ${json(await tail(ySlot))}; the keys are with ${json(await keysWith())}; the active tab is ${json(await activeTab())}`;
  // The split took the shown tab (x) into the new pane; the first shows y
  // or z: show y there. Then x is focused and typed in, then y (#141: once
  // in five runs on a loaded computer, both lines went to x). Done
  // SMOKE_SPLIT_TYPING_REPEAT times over, to repeat it under load.
  for (let round = 1; round <= SPLIT_TYPING_REPEAT; round++) {
    const [left, right] =
      round === 1
        ? ["inleft", "inright"]
        : [`inleft${round}`, `inright${round}`];
    await mouseClick(window.evaluate, `[data-tab="${yTab}"]`);
    await until(
      "both sessions side by side",
      async () => (await visible(xSlot)) && (await visible(ySlot)),
    );
    // The tab clicked hands its terminal the keys a moment later: once it
    // has, focusing x is not undone.
    await until("y's terminal given the keys", () =>
      window.evaluate(`!!document.activeElement?.closest(${json(ySlot)})`),
    );
    await focusTerminal(window.evaluate, xSlot);
    await keys.type(`${left}\r`);
    await focusTerminal(window.evaluate, ySlot);
    await keys.type(`${right}\r`);
    try {
      await until(
        "each typed line echoed in its own pane",
        async () =>
          (await ran(window.evaluate, xSlot, left)) &&
          (await ran(window.evaluate, ySlot, right)),
      );
    } catch (error) {
      fail(
        `${error.message} (round ${round} of ${SPLIT_TYPING_REPEAT}); ${await whereTyped()}`,
      );
    }
    if (
      (await ranAnywhere(window.evaluate, xSlot, right)) ||
      (await ranAnywhere(window.evaluate, ySlot, left))
    )
      fail(`typing in one pane reached the other's device (round ${round})`);
  }
  step(
    `split in the session window: two sessions side by side, each typing to its own device${SPLIT_TYPING_REPEAT > 1 ? ` (${SPLIT_TYPING_REPEAT} times)` : ""}`,
  );

  // The same with the core's layout answers held back (#141), as on a
  // computer too busy to answer: a focus given a moment later never takes
  // the keys from where they went meanwhile.
  const holdAnswers = () =>
    window.evaluate(`(() => {
      window.__smokeLayoutInFlight = 0;
      window.__smokeHoldLayoutAnswers = new Promise((resolve) => (window.__smokeReleaseLayoutAnswers = resolve));
    })()`);
  const releaseAnswers = () =>
    window.evaluate(`(() => {
      const release = window.__smokeReleaseLayoutAnswers;
      delete window.__smokeHoldLayoutAnswers;
      delete window.__smokeReleaseLayoutAnswers;
      release?.();
    })()`);
  /** Every held answer given, then `tab`'s pane active with the keys. */
  const settledWith = (what, tab) =>
    until(what, async () =>
      window.evaluate(`(() => {
        if ((window.__smokeLayoutInFlight ?? 0) !== 0) return false;
        const slot = document.querySelector(${json(`.slot[data-tab="${tab}"]`)});
        return !!slot && slot.matches("[data-active]") && !!document.activeElement && slot.contains(document.activeElement);
      })()`),
    ).catch(async (error) => fail(`${error.message}; ${await whereTyped()}`));
  // (1) Focus moved to another pane while the first pane's activation is
  // on its way: the first pane, made active by its answer, takes nothing.
  try {
    await holdAnswers();
    await focusTerminal(window.evaluate, xSlot);
    await keys.type("heldleft\r");
    await focusTerminal(window.evaluate, ySlot);
    if ((await keysWith()) !== String(yTab))
      fail(`focusing y left the keys with ${json(await keysWith())}`);
  } finally {
    await releaseAnswers();
  }
  await settledWith("y's pane active with the keys, the answers given", yTab);
  await keys.type("heldright\r");
  await until(
    "each line typed while the answers were held echoed in its own pane",
    async () =>
      (await ran(window.evaluate, xSlot, "heldleft")) &&
      (await ran(window.evaluate, ySlot, "heldright")),
  ).catch(async (error) => fail(`${error.message}; ${await whereTyped()}`));
  if (
    (await ranAnywhere(window.evaluate, xSlot, "heldright")) ||
    (await ranAnywhere(window.evaluate, ySlot, "heldleft"))
  )
    fail("typing in one pane reached the other's device (answers held)");
  // (2) A tab clicked (its terminal to take the keys once shown), then a
  // click on the terminal that has the keys before the answer: the keys
  // stay there, and its pane is made active again.
  const zTab = (await windowTabs(window))
    .map((tab) => tab.id)
    .find((id) => id !== xTab && id !== yTab);
  await focusTerminal(window.evaluate, xSlot);
  await settledWith("x's pane active with the keys", xTab);
  try {
    await holdAnswers();
    await mouseClick(window.evaluate, `[data-tab="${zTab}"]`);
    await mouseClick(window.evaluate, `${xSlot} .terminal`);
  } finally {
    await releaseAnswers();
  }
  await settledWith(
    "x's pane active again with the keys, the tab clicked before shown",
    xTab,
  );
  await keys.type("afterclick\r");
  await until("the line typed after the click echoed in x", () =>
    ran(window.evaluate, xSlot, "afterclick"),
  ).catch(async (error) => fail(`${error.message}; ${await whereTyped()}`));
  if (await ranAnywhere(window.evaluate, slot(zTab), "afterclick"))
    fail("the line typed after the click went to the tab clicked before");
  // y shown again in its pane, with the keys, for what follows.
  await mouseClick(window.evaluate, `[data-tab="${yTab}"]`);
  await until(
    "both sessions side by side again",
    async () => (await visible(xSlot)) && (await visible(ySlot)),
  );
  await until("y's terminal given the keys again", () =>
    window.evaluate(`!!document.activeElement?.closest(${json(ySlot)})`),
  );
  step(
    "with the core's layout answers held back, a pane made active late took no keys from the pane focused meanwhile, nor from a terminal clicked meanwhile",
  );
  if (screenshot) await screenshot("session-window-split");

  // Search, copy and paste, and highlighting there.
  await focusTerminal(window.evaluate, ySlot);
  await keys.press("F", "KeyF", 70, CTRL | SHIFT);
  await until("the search bar", () =>
    window.evaluate(
      `document.activeElement?.matches(${json(`${ySlot} [data-terminal-search] input[name=search]`)}) ?? false`,
    ),
  );
  await keys.type("inright");
  await until("a match", async () =>
    /^\d+ of [1-9]/.test(
      await window.evaluate(
        `document.querySelector(${json(`${ySlot} [data-search-results]`)}).textContent`,
      ),
    ),
  );
  await keys.press("Escape", "Escape", 27);
  const savedClipboard = readClipboard();
  try {
    await window.evaluate(`(() => {
      const terminal = document.querySelector('${ySlot} .terminal').xterm;
      const buffer = terminal.buffer.active;
      for (let y = buffer.length - 1; y >= 0; y--) {
        if (buffer.getLine(y).translateToString(true).includes("$ inright")) {
          terminal.selectLines(y, y);
          return;
        }
      }
    })()`);
    await focusTerminal(window.evaluate, ySlot);
    await keys.press("C", "KeyC", 67, CTRL | SHIFT);
    await until("the selection copied", () =>
      readClipboard().includes("inright"),
    );
    writeClipboard("pastedhere");
    await keys.press("V", "KeyV", 86, CTRL | SHIFT);
    // The paste goes through its plan first: Enter only once it is in.
    await until("the pasted text on the line", async () =>
      (await screenOf(window.evaluate, ySlot)).includes("$ pastedhere"),
    );
    await keys.type("\r");
    await until("the paste echoed", () =>
      ran(window.evaluate, ySlot, "pastedhere"),
    );
  } finally {
    writeClipboard(savedClipboard);
  }
  await keys.type("down\r");
  await until("down echoed", () => ran(window.evaluate, ySlot, "down")).catch(
    async (error) =>
      fail(
        `${error.message}; focus in ${await window.evaluate("document.activeElement?.outerHTML.slice(0, 120) ?? null")}; screen ${json(await screenOf(window.evaluate, ySlot))}`,
      ),
  );
  await until("the built-in rules colouring down", () =>
    window.evaluate(`(() => {
      const slot = document.querySelector('${ySlot} .terminal');
      const buffer = slot.xterm.buffer.active;
      return slot.highlights.shown().some((cell) =>
        buffer.getLine(cell.line)?.translateToString(true).slice(cell.col, cell.col + cell.width) === "down");
    })()`),
  ).catch(async (error) => {
    const seen = await window.evaluate(`(() => {
      const slot = document.querySelector('${ySlot} .terminal');
      const buffer = slot.xterm.buffer.active;
      const lines = [];
      for (let y = 0; y < buffer.length; y++) {
        const text = buffer.getLine(y).translateToString(true);
        if (text.trim()) lines.push([y, text]);
      }
      return {
        focus: document.hasFocus(),
        visibility: document.visibilityState,
        shown: slot.highlights.shown(),
        lines,
        viewport: buffer.viewportY,
        rows: slot.xterm.rows,
      };
    })()`);
    fail(`${error.message}; window ${json(seen)}`);
  });
  step(
    "search, copy, paste and keyword highlighting worked in the session window",
  );

  // Zoom and theme from the main window reach it.
  const fontSize = () =>
    window.evaluate(
      `document.querySelector('${ySlot} .terminal').xterm.options.fontSize`,
    );
  const size = await fontSize();
  await main.press("=", "Equal", 187, CTRL);
  await until(
    "the larger font there too",
    async () => (await fontSize()) === size + 1,
  );
  await main.press("0", "Digit0", 48, CTRL);
  await until(
    "the default font there too",
    async () => (await fontSize()) !== size + 1,
  );
  const theme = () => window.evaluate("document.documentElement.dataset.theme");
  const themeBefore = await theme();
  await openPreferences(evaluate);
  const choose = (value) =>
    evaluate(`(() => {
      const field = document.querySelector("[data-view=preferences] [name=preference-theme]");
      const before = field.value;
      field.value = ${json(value)};
      field.dispatchEvent(new Event("change", { bubbles: true }));
      return before;
    })()`);
  const chosenBefore = await choose(themeBefore === "dark" ? "light" : "dark");
  await until(
    "the other theme there too",
    async () => (await theme()) !== themeBefore,
  );
  await choose(chosenBefore);
  await until(
    "the theme back there too",
    async () => (await theme()) === themeBefore,
  );
  await closePreferences(evaluate);
  step(
    "a zoom and a theme change in the main window reached the session window",
  );

  // Dock all back: every session, connected, with its scrollback.
  await sessionAction(window.evaluate, "dock-all", ySlot).catch(
    async (error) => {
      await mouseClick(window.evaluate, `${ySlot} [data-session-menu]`);
      const entry = await until("the menu", () =>
        window.evaluate(`(() => {
          const entry = document.querySelector("[data-session-actions] [data-session-action=dock-all]");
          return entry ? { title: entry.title, disabled: entry.ariaDisabled === "true" } : document.querySelector("[data-session-actions]") && "none";
        })()`),
      );
      fail(`${error.message}: ${json(entry)}`);
    },
  );
  window.devtools.close();
  await gone(`session-${first}`);
  const docked = await until("the three sessions back", async () => {
    const back = (await tabs()).filter((tab) => !known.has(tab.id));
    return back.length === 3 && back;
  });
  // Each tab says connecting until its terminal has attached (as after
  // Dock back above): then connected. Read at once, a loaded computer
  // showed them still connecting (#141, not a focus fault).
  await until(
    "the three sessions back connected",
    async () =>
      (await tabs()).filter(
        (tab) => !known.has(tab.id) && tab.state === "connected",
      ).length === 3,
  ).catch(async (error) =>
    fail(
      `${error.message}: Dock all back left ${json((await tabs()).filter((tab) => !known.has(tab.id)))}`,
    ),
  );
  for (const word of ["inleft", "inright"]) {
    let found = false;
    for (const tab of docked) {
      await show(tab.id);
      if (await ranAnywhere(evaluate, slot(tab.id), word)) found = true;
    }
    if (!found) fail(`Dock all back lost the scrollback with ${word}`);
  }
  step(
    "Dock all back returned every session to the main window, connected, with its scrollback, and closed the window",
  );
}
