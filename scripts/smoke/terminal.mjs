// Areas of the end-to-end smoke test (scripts/smoke.mjs). What happens in a terminal: themes and search, highlighting, snippets, keys,
// pastes, web links.

import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  checkContrast,
  HOST_EDITOR,
  PASSWORD,
  SHOWN_SESSION,
  SSH_PORT,
  USERNAME,
  appData,
  checkHeaderLine,
  clickButton,
  closeHostEditor,
  closePreferences,
  closeUnsavedForm,
  expandFolder,
  fail,
  foldedToolEntries,
  menuEntries,
  mouseClick,
  openHostEditor,
  openPreferences,
  openedLinks,
  paletteChoose,
  paneTool,
  pressKey,
  readClipboard,
  saveHostEdits,
  sessionAction,
  showDetails,
  showSessionTab,
  showSideView,
  until,
  workspace,
  writeClipboard,
  chooseEntry,
} from "./helpers.mjs";

/**
 * Keyword highlighting: the built-in rules colour what the shown session
 * prints (typed text echoed a character at a time included), the screen's
 * text and the log stay as they were, the preference turns it off, and a
 * workspace rule is added, turned off and broken from the app and on disk.
 */
export async function highlighting({
  evaluate,
  fillForm,
  type,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const rulesFile = join(workspace, "_highlights.yaml");
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  // The session tried on: once the rules' tab is beside it, the other
  // pane may be the active one.
  const sessionTab = await evaluate(
    `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
  );
  const sessionSlot = `.slot[data-tab="${sessionTab}"]`;
  // The last row holding `mark`, its text, the cells coloured on it, and
  // the terminal's palette colours the rules below name.
  const row = (mark) =>
    evaluate(`(() => {
      const slot = document.querySelector('${sessionSlot} .terminal');
      const terminal = slot.xterm;
      const buffer = terminal.buffer.active;
      const theme = terminal.options.theme;
      for (let y = buffer.length - 1; y >= 0; y--) {
        const text = buffer.getLine(y).translateToString(true);
        if (!text.includes(${json(mark)})) continue;
        const cells = slot.highlights.shown().filter((cell) => cell.line === y);
        return {
          text,
          cells,
          palette: {
            red: theme.red,
            cyan: theme.cyan,
            "bright-blue": theme.brightBlue,
            magenta: theme.magenta,
          },
        };
      }
      return null;
    })()`);
  // Whether the row holding `mark` has exactly `expected` ([word, colour]).
  const coloured = async (mark, expected) => {
    const found = await row(mark);
    if (!found) return false;
    const want = expected
      .map(([word, color]) => ({
        col: found.text.indexOf(word),
        width: word.length,
        color: found.palette[color],
      }))
      .sort((a, b) => a.col - b.col);
    const got = found.cells
      .map(({ col, width, color }) => ({ col, width, color }))
      .sort((a, b) => a.col - b.col);
    return json(got) === json(want) || Promise.reject(json(got));
  };
  /** How far the terminal, and the elements round it, are scrolled. */
  const scrolled = () =>
    evaluate(`(() => {
      const terminal = document.querySelector('${sessionSlot} .terminal');
      const { viewportY, baseY, cursorY, length } = terminal.xterm.buffer.active;
      const moved = [];
      for (let e = terminal.querySelector("textarea"); e; e = e.parentElement)
        if (e.scrollTop) moved.push(e.className + " " + e.scrollTop);
      const canvas = terminal.querySelector(".xterm-screen canvas");
      return JSON.stringify({ viewportY, baseY, cursorY, length, moved,
        rows: terminal.xterm.rows, height: terminal.clientHeight,
        screen: terminal.querySelector(".xterm-screen").style.height,
        canvas: canvas?.style.height });
    })()`);
  const setPreference = (name, value) =>
    evaluate(`(() => {
      const field = document.querySelector("[data-view=preferences] [name=${name}]");
      field.checked = ${json(value)};
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const RULES = "[data-view=highlights]";
  /** Opens the rules' tab from the preferences (which name the rules
   * beside the switch) and splits it into a pane of its own, below the
   * terminal the rules are tried on (down, so long lines do not wrap). */
  const openRulesBeside = async () => {
    await openPreferences(evaluate);
    await mouseClick(
      evaluate,
      `[data-view=preferences] [data-open-highlights]`,
    );
    await until("the highlight rules tab", () =>
      evaluate(`(() => {
        const view = document.querySelector("${RULES}");
        return !!view && !view.closest("[hidden]");
      })()`),
    );
    // The Preferences tab would sit over the terminal.
    await mouseClick(evaluate, `[data-tab-view=preferences] [data-tab-close]`);
    await until(
      "the Preferences tab closed",
      async () => !(await exists("[data-tab-view=preferences]")),
    );
    await mouseClick(evaluate, `[data-tab-view=highlights]`);
    await paneTool(
      evaluate,
      `document.querySelector("[data-tab-view=highlights]").closest("[data-tab-bar]")`,
      "split-down",
      "the rules tab's pane",
    );
    await until("the rules' tab in a pane of its own", () =>
      evaluate(
        `document.querySelector("[data-tab-view=highlights]").closest("[data-tab-bar]").querySelectorAll("[data-tab]").length === 1`,
      ),
    );
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${sessionTab}"]`);
    await until("the rules' tab beside the terminal", () =>
      evaluate(`(() => {
        const view = document.querySelector(".slot[data-view-slot=highlights]");
        const session = document.querySelector('${sessionSlot}');
        return !!view && !view.hidden && !session.hidden &&
          view.dataset.pane !== session.dataset.pane;
      })()`),
    );
  };
  const focusTerminal = () =>
    evaluate(
      `document.querySelector('${sessionSlot} .xterm textarea').focus()`,
    );

  // Built-in rules: an interface, a state, IPv4 and IPv6 addresses. The
  // echo arrives a character at a time; the whole words are still found.
  const line = "hlcheck Gi0/1 is down via 10.0.0.1 and 2001:db8::1";
  const builtIn = [
    ["Gi0/1", "bright-blue"],
    ["down", "red"],
    ["10.0.0.1", "cyan"],
    ["2001:db8::1", "cyan"],
  ];
  await focusTerminal();
  await type(`${line}\r`);
  await until("the built-in highlights", () => coloured("hlcheck", builtIn));
  const shown = await row("hlcheck");
  if (!shown.text.endsWith(line)) {
    fail(`the screen's text changed: ${shown.text}`);
  }
  await screenshot("highlighting");
  step("the built-in rules highlighted an interface, a state and addresses");

  // The log holds the line as it came, highlighting or not.
  const logs = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name.endsWith(".log")) logs.push(path);
    }
  };
  await until("the highlighted line in a session log", () => {
    logs.length = 0;
    walk(join(appData, "logs"));
    const seen = logs.flatMap((log) =>
      readFileSync(log, "utf8")
        .split("\n")
        .filter((row) => row.includes("hlcheck")),
    );
    // Plain text, as typed (the prompt may sit on the line before it).
    if (seen.some((row) => row.endsWith(line) && !row.includes("\x1b"))) {
      return true;
    }
    throw new Error(`${logs.length} logs; lines: ${JSON.stringify(seen)}`);
  });
  step("the session log holds the line unchanged");

  // Turned off in the preferences: nothing is coloured; on again: back.
  // (The Preferences tab hides the terminal, so it is closed to look.)
  await openPreferences(evaluate);
  await setPreference("preference-highlighting", false);
  await until("highlighting off saved", () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8").includes(
      "highlighting: false",
    ),
  );
  await closePreferences(evaluate);
  await until("no highlights", () => coloured("hlcheck", []));
  await openPreferences(evaluate);
  await setPreference("preference-highlighting", true);
  await closePreferences(evaluate);
  await until("the highlights back", () => coloured("hlcheck", builtIn));
  step("the preference turned highlighting off and on again");

  // A workspace rule, added in the rules' tab beside the terminal, is
  // saved to the workspace and shows on that terminal.
  // On a computer that is never idle, as a busy one: xterm.js then gives a
  // terminal its new size only once it is on screen, and it is not to stay
  // above its newest output for that (#710).
  await evaluate(`(() => {
    window.wasIdle = window.requestIdleCallback;
    window.requestIdleCallback = (then) => setTimeout(() => window.wasIdle(then), 1500);
  })()`);
  try {
    await openRulesBeside();
  } finally {
    await evaluate(`(() => {
      window.requestIdleCallback = window.wasIdle;
      delete window.wasIdle;
    })()`);
  }
  await until("the split terminal at its newest line", async () => {
    const now = await scrolled();
    const { viewportY, baseY } = JSON.parse(now);
    return viewportY === baseY || Promise.reject(now);
  });
  await mouseClick(evaluate, `[data-rule=new]`);
  await until("the rule form", () => exists("[data-rule-form]"));
  await evaluate(`(() => {
    const select = document.querySelector("[data-rule-form] [name=rule-color]");
    select.value = "magenta";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm(
    { "rule-name": "smoke-word", "rule-pattern": "SMOKEWORD" },
    "[data-rule-form]",
  );
  await until(
    "the rule in the workspace",
    () =>
      existsSync(rulesFile) &&
      readFileSync(rulesFile, "utf8") ===
        "smoke-word:\n  pattern: SMOKEWORD\n  color: magenta\n",
  );
  await until("the rule listed", () =>
    exists("[data-highlight-rule=smoke-word][data-highlight-source=workspace]"),
  );
  const before = await scrolled();
  await focusTerminal();
  const focused = await scrolled();
  await type("hlrule SMOKEWORD\r");
  await until("the workspace rule's highlight", () =>
    coloured("hlrule", [["SMOKEWORD", "magenta"]]).catch(async (got) => {
      // Where the terminal is scrolled to: only what it shows is coloured.
      const now = await scrolled();
      throw new Error(
        `${got}; before ${before}, focused ${focused}, now ${now}`,
      );
    }),
  );
  step(
    "a rule added in the rules' tab was saved to the workspace and applied to the terminal beside it",
  );

  // One rule turned off: only its highlights go.
  await evaluate(`(() => {
    const box = document.querySelector("[data-highlight-rule=smoke-word] [name=rule-enabled]");
    box.checked = false;
    box.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await until("the rule saved as off", () =>
    readFileSync(rulesFile, "utf8").includes("enabled: false"),
  );
  await until("the rule's highlight gone", () => coloured("hlrule", []));
  await until("the other highlights kept", () => coloured("hlcheck", builtIn));
  step("turning one rule off removed only its highlights");

  // A broken pattern written on disk is reported and skipped; the other
  // rules keep working.
  writeFileSync(
    rulesFile,
    "smoke-word:\n  pattern: SMOKEWORD\n  color: magenta\nbroken:\n  pattern: 'Gi('\n  color: red\n",
  );
  await until("the broken rule reported", () =>
    exists("[data-highlight-rule=broken] [data-rule-error]"),
  );
  await until("the rule's highlight back", () =>
    coloured("hlrule", [["SMOKEWORD", "magenta"]]),
  );
  await until("the built-in highlights kept", () =>
    coloured("hlcheck", builtIn),
  );
  await screenshot("highlight-rules");
  step("a broken pattern was reported and skipped; the other rules work");

  // A rule typed and not saved (#666): closing the tab asks first.
  const kept = readFileSync(rulesFile, "utf8");
  await mouseClick(evaluate, `${RULES} [data-rule=new]`);
  await until("the rule form", () => exists("[data-rule-form]"));
  await closeUnsavedForm(
    evaluate,
    "highlights",
    "the form for a new highlight rule",
    "rule-name",
    "not-saved",
  );
  if (readFileSync(rulesFile, "utf8") !== kept)
    fail("closing the tab saved the rule that was not saved");
  rmSync(rulesFile);
  step(
    "closing the highlight rules with a rule not saved asked first: Cancel kept what was typed, Close tab dropped it",
  );
}

/**
 * Keys of the announced terminal type (#109): a host announcing vt100 sends
 * its own bytes for F1, F5, Home, Delete and the keypad (while the device has
 * turned application keypad mode on), a linux host the console's, and an
 * xterm host what xterm.js sends. The test server's `keys` command shows
 * each chunk it receives in hex.
 */
export async function terminalKeys({
  evaluate,
  fillForm,
  doubleClick,
  text,
  status,
  screen,
  type,
  devtools,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const press = async (key, code, windowsVirtualKeyCode) => {
    const event = { key, code, windowsVirtualKeyCode };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  const keys = {
    F1: () => press("F1", "F1", 112),
    F5: () => press("F5", "F5", 116),
    F12: () => press("F12", "F12", 123),
    Home: () => press("Home", "Home", 36),
    End: () => press("End", "End", 35),
    Delete: () => press("Delete", "Delete", 46),
    Numpad5: () => press("5", "Numpad5", 101),
    NumpadEnter: () => press("Enter", "NumpadEnter", 13),
  };
  // Each host, what it should have received for the keys in order, nothing
  // for a key its type does not have.
  const hosts = [
    {
      name: "keys-vt100",
      type: "vt100",
      expect: [
        ["F1", "1b4f50"],
        ["F5", "1b4f74"],
        ["F12", "1b5b32347e"],
        ["Home", "1b5b48"],
        ["End", "1b5b46"],
        ["Delete", "1b5b337e"],
        ["Numpad5", "1b4f75"],
        ["NumpadEnter", "1b4f4d"],
      ],
    },
    {
      name: "keys-linux",
      type: "linux",
      expect: [
        ["F1", "1b5b5b41"],
        ["F5", "1b5b5b45"],
        ["F12", "1b5b32347e"],
        ["Home", "1b5b317e"],
        ["End", "1b5b347e"],
        ["Delete", "1b5b337e"],
        ["Numpad5", "35"],
        ["NumpadEnter", "0d"],
      ],
    },
    {
      name: "keys-xterm",
      type: "xterm-256color",
      expect: [
        ["F1", "1b4f50"],
        ["F5", "1b5b31357e"],
        ["F12", "1b5b32347e"],
        ["Home", "1b5b48"],
        ["End", "1b5b46"],
        ["Delete", "1b5b337e"],
        ["Numpad5", "35"],
        ["NumpadEnter", "0d"],
      ],
    },
  ];
  for (const host of hosts) {
    writeFileSync(
      join(workspace, `${host.name}.yaml`),
      `address: 127.0.0.1\nport: ${SSH_PORT}\nterminal_type: ${host.type}\n`,
    );
    const button = `[data-host="${host.name}.yaml"]`;
    await until("the host in the tree", () => exists(button));
    await doubleClick(button);
    await until("the credentials prompt", async () =>
      (await text("main h2")).includes(host.name),
    );
    await fillForm({ username: USERNAME, password: PASSWORD });
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the shell prompt", async () =>
      (await screen()).includes("test-ssh$"),
    );
    // The device turns application keypad mode on, as a menu program does.
    await type("keys\r");
    await until("the keys command running", async () =>
      /keys\s*$/.test((await screen()).trimEnd()),
    );
    for (const [name, hex] of host.expect) {
      const before = (await screen()).match(/key [0-9a-f]+/g)?.length ?? 0;
      await keys[name]();
      if (hex === null) {
        // Nothing is sent: a key that is sent afterwards is the next line.
        await keys.Delete();
        await until(`${host.name}: Delete after ${name}`, async () => {
          const lines = (await screen()).match(/key [0-9a-f]+/g) ?? [];
          return lines.length === before + 1 && lines.at(-1) === "key 1b5b337e";
        });
        continue;
      }
      await until(`${host.name}: ${name} sent ${hex}`, async () => {
        const lines = (await screen()).match(/key [0-9a-f]+/g) ?? [];
        return lines.length > before && lines.at(-1) === `key ${hex}`;
      });
    }
    await type("q");
    await until("the prompt after keys", async () =>
      /q\s*test-ssh\$/.test(await screen()),
    );
    step(`a ${host.type} host sent the keys of its terminal type`);
    // Close the session (answering the question a live one asks) and
    // forget the host, so later steps find the tree as it was.
    const tab = await evaluate(
      `document.querySelector(${JSON.stringify(SHOWN_SESSION)})?.dataset.tab ?? null`,
    );
    if (tab === null) fail("no tab shows the keys session");
    await mouseClick(
      evaluate,
      `[data-tab-bar] [data-tab="${tab}"] [data-tab-close]`,
    );
    await until(
      "the keys tab closed or its question",
      async () =>
        (await exists("[data-confirm-close]")) ||
        !(await exists(`.slot[data-tab="${tab}"]`)),
    );
    if (await exists("[data-confirm-close]")) {
      await mouseClick(evaluate, "[data-confirm=close]");
    }
    await until(
      "the keys tab closed",
      async () => !(await exists(`.slot[data-tab="${tab}"]`)),
    );
    rmSync(join(workspace, `${host.name}.yaml`));
    await until(
      "the keys host gone from the tree",
      async () => !(await exists(button)),
    );
  }
}

/**
 * Snippets: the empty Snippets view offers the first, which is created
 * and saved to the workspace; the view's filter narrows the list; it is
 * sent to a host session from the view and from the palette (its host's
 * fields filled in, the other variable asked for, line by line), edited,
 * deleted, and one written on disk shows in the view.
 */
export async function snippets({
  evaluate,
  fillForm,
  doubleClick,
  text,
  status,
  screen,
  type,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const file = join(workspace, "_snippets.yaml");
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const fileText = () => (existsSync(file) ? readFileSync(file, "utf8") : "");

  // A session to an inventory host (added on disk: earlier parts deleted
  // the others), whose fields fill the variables.
  const hostFile = join(workspace, "snip-r1.yaml");
  writeFileSync(
    hostFile,
    `address: 127.0.0.1\nport: ${SSH_PORT}\nsite: SMK1\nencoding: windows-1252\n`,
  );
  const hostButton = '[data-host="snip-r1.yaml"]';
  await until("the host in the tree", () => exists(hostButton));
  await doubleClick(hostButton);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("snip-r1"),
  );
  await fillForm({ username: USERNAME, password: PASSWORD });
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );

  // With none yet, the Snippets view says what they are and offers the
  // first; created there, saved to the workspace's snippets file.
  await showSideView(evaluate, "snippets");
  await until("the empty Snippets view", () =>
    exists("[data-snippets] [data-snippets-empty] [data-snippet-first]"),
  );
  await clickOn("[data-snippet-first]");
  // The editor opens in a tab of its own (#10, item 8), not in the view
  // and not window-modal; Cancel closes the tab, the view stays.
  const inTab =
    ".slot.view:not([hidden]) [data-view=snippet] form[data-snippet-form]";
  await until("the snippet editor tab", () => exists(inTab));
  if (await exists("[aria-modal=true]")) fail("the snippet editor is modal");
  await clickOn("[data-snippet-cancel]");
  await until(
    "the snippet editor tab closed by Cancel",
    async () => !(await exists(inTab)),
  );
  await clickOn("[data-snippet-first]");
  await until("the snippet editor tab", () => exists(inTab));
  await fillForm(
    {
      "snippet-name": "Smoke check",
      "snippet-group": "Smoke",
      "snippet-text": "snipA {{address}} {{name}} {{site}}\nsnipB {{vlan}}\n",
    },
    "[data-snippet-form]",
  );
  // The variables found in the text are listed beside it.
  await until("the variables found beside the text", () =>
    evaluate(
      `[...document.querySelectorAll("[data-snippet-found-variable]")].map((c) => c.dataset.snippetFoundVariable).join(",") === "address,name,site,vlan"`,
    ),
  );
  await until(
    "the snippet in the workspace",
    () =>
      fileText() ===
      "Smoke check:\n  group: Smoke\n  text: |\n    snipA {{address}} {{name}} {{site}}\n    snipB {{vlan}}\n",
  );
  await until("the snippet in the panel", () =>
    exists('[data-snippet-group=Smoke] [data-snippet="Smoke check"]'),
  );
  step("a snippet created in the panel was saved to the workspace");

  // Closing the tab with unsaved text asks first (#10): Cancel keeps the
  // tab and the text, Discard closes it and writes nothing.
  const savedText = fileText();
  // Typed, not submitted (fillForm submits).
  await evaluate(`(() => {
    const area = document.querySelector("[data-view=snippet] textarea");
    area.value += "unsaved edit\\n";
    area.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await until("the unsaved mark", () =>
    exists("[data-view=snippet][data-unsaved]"),
  );
  const snippetTab = await evaluate(
    `document.querySelector(${json(inTab)})?.closest(".slot")?.dataset.tab ?? null`,
  );
  if (snippetTab === null) fail("no tab holds the snippet editor");
  const closeSnippetTab = () =>
    clickOn(`[data-tab-bar] [data-tab="${snippetTab}"] [data-tab-close]`);
  await closeSnippetTab();
  await until("the unsaved-changes question", () =>
    exists("[data-confirm-unsaved]"),
  );
  await clickOn("[data-confirm-unsaved] [data-unsaved=cancel]");
  await until(
    "the question answered",
    async () => !(await exists("[data-confirm-unsaved]")),
  );
  if (!(await exists(inTab))) fail("Cancel closed the snippet editor tab");
  if (
    !(await evaluate(
      `document.querySelector("[data-view=snippet] textarea").value.includes("unsaved edit")`,
    ))
  )
    fail("Cancel dropped the snippet's text");
  await closeSnippetTab();
  await until("the unsaved-changes question", () =>
    exists("[data-confirm-unsaved]"),
  );
  await clickOn("[data-confirm-unsaved] [data-unsaved=discard]");
  await until(
    "the snippet editor tab closed by Discard",
    async () => !(await exists(inTab)),
  );
  if (fileText() !== savedText) fail("Discard changed the snippets file");
  step("closing a snippet tab with unsaved text asked first");

  // A git pull changes the snippet while its tab holds an edit (#521): the
  // tab shows both and saves nothing until told which to keep.
  const changedOnDisk = "[data-view=snippet] [data-changed-on-disk]";
  const typeMore = async (line) => {
    await evaluate(`(() => {
      const area = document.querySelector("[data-view=snippet] textarea");
      area.value += ${json(`${line}\n`)};
      area.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await until("the unsaved mark", () =>
      exists("[data-view=snippet][data-unsaved]"),
    );
  };
  const textShown = () =>
    evaluate(`document.querySelector("[data-view=snippet] textarea").value`);
  const pulled = savedText.replace("snipB", "snipPulled");
  await clickOn('[data-snippet-edit="Smoke check"]');
  await until("the snippet's editor tab", () => exists(inTab));
  await typeMore("mine");
  writeFileSync(file, pulled);
  await until("both versions shown", () => exists(changedOnDisk));
  await screenshot("snippet-changed-on-disk");
  await clickOn(`${changedOnDisk} [data-changed-keep=theirs]`);
  await until("the question answered", async () => {
    const shown = await textShown();
    return (
      !(await exists(changedOnDisk)) &&
      shown.includes("snipPulled") &&
      !shown.includes("mine")
    );
  });
  await typeMore("mine again");
  writeFileSync(file, savedText);
  await until("both versions shown again", () => exists(changedOnDisk));
  await clickOn(`${changedOnDisk} [data-changed-keep=mine]`);
  await until(
    "the question answered",
    async () => !(await exists(changedOnDisk)),
  );
  if (fileText() !== savedText) fail("Keep mine wrote before Save");
  await clickOn("[data-view=snippet] [data-snippet-save]");
  await until("the kept text in the file", () => {
    const written = fileText();
    return written.includes("mine again") && written.includes("snipPulled");
  });
  // Back as it was for what follows: with nothing edited, the tab follows.
  writeFileSync(file, savedText);
  await until("the tab showing the file as it is", async () => {
    const shown = await textShown();
    return shown.includes("snipB") && !shown.includes("mine again");
  });
  await clickOn("[data-snippet-cancel]");
  await until(
    "the snippet editor tab closed",
    async () => !(await exists(inTab)),
  );
  step(
    "a snippet changed on disk while it was edited: both shown, theirs taken once, mine kept once and saved",
  );

  // The steps are written in the editor (#162): a text becomes steps, a
  // step with a bad pattern shows the core's problem beside the field and
  // cannot be saved, and fixed it is written to the snippets file beside
  // the other snippets. Nothing is run from here.
  const setField = (selector, value) =>
    evaluate(`(() => {
      const element = document.querySelector(${json(selector)});
      if (!element) throw new Error("no field " + ${json(selector)});
      element.value = ${json(value)};
      element.dispatchEvent(new Event(element.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
    })()`);
  const stepField = (at, field) =>
    `[data-view=snippet] [data-step="${at}"] [data-step-field=${field}]`;
  await clickOn("[data-snippet-new]");
  await until("the snippet editor tab", () => exists(inTab));
  await setField("#snippet-name", "Smoke steps");
  await setField("#snippet-text", "show clock");
  await clickOn("[data-snippet-use-steps]");
  await until("the steps editor", () =>
    exists("[data-view=snippet] [data-steps-editor]"),
  );
  if (await exists("[data-view=snippet] textarea"))
    fail("the text is still there beside the steps");
  await clickOn("[data-view=snippet] [data-step-add]");
  await until("a second step", () => exists(stepField(1, "send")));
  await setField(stepField(1, "send"), "echo ready");
  await setField(stepField(1, "wait"), "for");
  await until("the pattern field", () => exists(stepField(1, "waitPattern")));
  await setField(stepField(1, "waitPattern"), "/[unclosed/");
  await until("the core's problem beside the field", () =>
    exists('[data-view=snippet] [data-step="1"] [data-step-problem="wait:1"]'),
  );
  if (
    !(await evaluate(
      `document.querySelector("[data-view=snippet] [data-snippet-save]").disabled`,
    ))
  )
    fail("Save is on with a step the core refuses");
  step("a step with a bad pattern showed its problem and could not be saved");
  await setField(stepField(1, "waitPattern"), "/ready/");
  await setField(stepField(1, "timeout"), "7");
  await until(
    "the problem gone",
    async () => !(await exists("[data-view=snippet] [data-step-problem]")),
  );
  await clickOn("[data-view=snippet] [data-snippet-save]");
  await until("the steps in the snippets file", () => {
    const written = fileText();
    return (
      written.includes("Smoke steps:") &&
      written.includes("- show clock") &&
      written.includes("wait: /ready/") &&
      written.includes("timeout: 7") &&
      written.includes("Smoke check:") &&
      !written.includes("unclosed")
    );
  });
  step("steps added in the snippet editor were checked and saved to the file");
  // Back as it was for what follows.
  await clickOn("[data-snippet-cancel]");
  await until(
    "the steps editor tab closed",
    async () => !(await exists(inTab)),
  );
  writeFileSync(file, savedText);
  await until(
    "the steps snippet gone from the panel",
    async () => !(await exists('[data-snippet="Smoke steps"]')),
  );

  // The filter narrows the list as the user types (the core matches every
  // word in the name, group or text), keeping the groups.
  const saved = fileText();
  writeFileSync(
    file,
    `${saved}Clock: show clock
`,
  );
  await until("a second snippet in the view", () =>
    exists('[data-snippet-group=""] [data-snippet=Clock]'),
  );
  const filter = async (query) => {
    await evaluate(`(() => {
      const input = document.querySelector("input[name=snippet-filter]");
      input.value = ${json(query)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  };
  const listed = () =>
    evaluate(
      `[...document.querySelectorAll("[data-snippets] [data-snippet]")].map((b) => b.dataset.snippet)`,
    );
  const filtered = async (query, expected) => {
    await filter(query);
    await until(`the snippets matching ${json(query)}`, async () => {
      const names = await listed();
      return json(names) === json(expected);
    });
  };
  await filtered("snipb", ["Smoke check"]);
  await filtered("SMOKE {{vlan}}", ["Smoke check"]);
  await filtered("clock", ["Clock"]);
  await filtered("nothing-like-it", []);
  await until("the no-match message", () => exists("[data-snippets-none]"));
  await filtered("", ["Clock", "Smoke check"]);
  writeFileSync(file, saved);
  await until(
    "the second snippet gone",
    async () => json(await listed()) === json(["Smoke check"]),
  );
  const target = await evaluate(
    `document.querySelector("[data-snippet-target]").dataset.snippetTarget`,
  );
  if (target !== "snip-r1") fail(`snippets are sent to ${json(target)}`);
  step("the Snippets view filtered by name, group and text as typed");

  // Sent from the panel: the host's address, name and site are filled in,
  // the unknown variable is asked for, and each line arrives as its own.
  const sent = async (vlan) => {
    const shown = await screen();
    const lines = `test-ssh$ snipA 127.0.0.1 snip-r1 SMK1\ntest-ssh$ snipB ${vlan}\ntest-ssh$`;
    if (shown.includes(lines)) return true;
    const error = await text(".edit-error");
    throw new Error(`${json(shown.trimEnd().slice(-300))} ${error}`);
  };
  const answer = async (vlan) => {
    const asked = await until("the variables asked for", () =>
      evaluate(`(() => {
        const dialog = document.querySelector("${SHOWN_SESSION} [data-snippet-variables]");
        return dialog && [...dialog.querySelectorAll("[data-variable]")].map((i) => i.dataset.variable);
      })()`),
    );
    if (json(asked) !== json(["vlan"])) fail(`asked for ${json(asked)}`);
    // Over its own pane only (#79): nothing window-modal.
    if (await exists("[aria-modal=true]"))
      fail("the variables question is modal");
    await fillForm(
      { "variable-0": vlan },
      `${SHOWN_SESSION} [data-snippet-variables] form`,
    );
  };
  // Two lines: the paste confirmation shows them first (on by default).
  const confirmLines = async (vlan) => {
    const shown = await until("the paste confirmation", () =>
      evaluate(`(() => {
        const card = document.querySelector("${SHOWN_SESSION} [data-paste-confirm]");
        return card && {
          environment: card.dataset.pasteConfirm,
          lines: card.querySelector("[data-paste-lines]").dataset.pasteLines,
          text: card.querySelector("[data-paste-text]").textContent,
        };
      })()`),
    );
    const expected = {
      environment: "none",
      lines: "2",
      text: `snipA 127.0.0.1 snip-r1 SMK1\nsnipB ${vlan}\n`,
    };
    if (json(shown) !== json(expected)) {
      fail(`the paste confirmation shows ${json(shown)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste=send]`);
  };
  await clickOn('[data-snippet="Smoke check"]');
  await answer("42");
  await confirmLines("42");
  await until("the snippet's lines in the session", () => sent("42"));
  await screenshot("snippet-sent");
  step(
    "a snippet sent from the panel filled the host's fields, asked the rest",
  );

  // Sent from the palette: `>` searches the snippets, Enter sends.
  await showSideView(evaluate, "hosts");
  await chooseEntry(evaluate, "[data-workspace-menu]", "search");
  await until("the palette", () => exists("input[name=palette-query]"));
  await evaluate(`(() => {
    const input = document.querySelector("input[name=palette-query]");
    input.value = ">smoke";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await until("the snippet in the palette", () =>
    exists('[data-snippet-hit="Smoke check"]'),
  );
  await evaluate(
    `document.querySelector("input[name=palette-query]").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`,
  );
  await answer("43");
  await confirmLines("43");
  await until("the snippet's lines sent from the palette", () => sent("43"));
  step("a snippet sent from the command palette");

  // Edited (renamed) and deleted from the panel.
  await showSideView(evaluate, "snippets");
  await clickOn('[data-snippet-edit="Smoke check"]');
  // Edit opens the snippet in its editor tab (the new snippet's tab moved
  // to its name when saved).
  await until("the snippet's editor tab", () =>
    exists(
      '.slot.view:not([hidden]) [data-view=snippet] form[data-snippet-editing="Smoke check"]',
    ),
  );
  await fillForm({ "snippet-name": "Smoke renamed" }, "[data-snippet-form]");
  await until("the renamed snippet in the workspace", () =>
    fileText().startsWith("Smoke renamed:\n  group: Smoke\n"),
  );
  // The panel lists the new name once the workspace's reload reached it,
  // which is after the file was written (main failed here once: "is not
  // on screen").
  await until("the renamed snippet in the panel", () =>
    exists('[data-snippet-delete="Smoke renamed"]'),
  );
  await clickOn('[data-snippet-delete="Smoke renamed"]');
  await until("the delete confirmation", () =>
    evaluate(
      `[...document.querySelectorAll("[role=dialog] button")].some((b) => b.textContent.trim() === "Delete")`,
    ),
  );
  await clickButton(evaluate, "Delete", "[role=dialog]");
  await until("the snippets file gone", () => !existsSync(file));
  await until(
    "the snippet gone from the panel",
    async () => !(await exists("[data-snippet]")),
  );
  await until("the empty Snippets view again", () =>
    exists("[data-snippets-empty]"),
  );
  step("a snippet was renamed and deleted from the panel");

  // Written on disk (a teammate's, from git): shown in the panel.
  const fromDisk = "From disk: show clock  # ask Kim first\n";
  writeFileSync(file, fromDisk);
  await until("the snippet from disk in the panel", () =>
    exists('[data-snippet="From disk"]'),
  );
  step("a snippet written on disk showed in the panel");

  // Deleting it would remove its comment (#533): the app names it and asks,
  // over the delete confirmation. Cancel saves nothing and says so there.
  const lost = "[data-lost-comments]";
  await clickOn('[data-snippet-delete="From disk"]');
  await until("the delete confirmation of the snippet from disk", () =>
    exists("[role=dialog]"),
  );
  await clickButton(evaluate, "Delete", "[role=dialog]");
  await until("the question about the comment", () => exists(lost));
  const named = await text(`${lost} li`);
  if (named !== "# ask Kim first")
    fail(`the question about the comment names ${json(named)}`);
  await screenshot("lost-comments");
  await clickOn(`${lost} [data-lost-comments-answer=cancel]`);
  await until("the reason in the delete confirmation", async () =>
    (await text("[role=dialog] [role=alert]"))?.includes("Nothing was saved"),
  );
  if (fileText() !== fromDisk)
    fail(`Cancel changed the snippets file: ${json(fileText())}`);
  await clickButton(evaluate, "Delete", "[role=dialog]");
  await until("the question about the comment again", () => exists(lost));
  await clickOn(`${lost} [data-lost-comments-answer=remove]`);
  await until(
    "the snippets file gone with the comment",
    () => !existsSync(file),
  );
  await until(
    "the snippet from disk gone",
    async () => !(await exists("[data-snippet]")),
  );
  step("deleting a snippet with a comment in the file asked first");

  // The button bar (#107): a snippet the host pins (by a name in another
  // case) is a button under the terminal; a click sends it as a key does,
  // and the bar can be hidden and brought back. The bar follows the
  // active pane, and the rename above left the snippet's editor tab in
  // front (the session is still open in its own tab): the session first.
  await showSessionTab(evaluate, "snip-r1");
  const hostText = readFileSync(hostFile, "utf8");
  writeFileSync(file, "Bar check: later 0 bar-click-ok\n");
  writeFileSync(hostFile, `${hostText}buttons: [bar check, No such snippet]\n`);
  const bar = "[data-button-bar]";
  await until("the button bar", () =>
    exists(`${bar} [data-button="bar check"]`),
  );
  if (
    !(await exists(
      `${bar} [data-button="No such snippet"][aria-disabled=true]`,
    ))
  )
    fail("a pin naming no snippet is not shown disabled");
  const barSends = async () => {
    const shown = await screen();
    return [...shown.matchAll(/(?<!later 0 )bar-click-ok/g)].length;
  };
  await clickOn(`${bar} [data-button="bar check"]`);
  await until("the button's output", async () => (await barSends()) >= 1);
  await sleep(1500);
  if ((await barSends()) !== 1)
    fail("the button sent its snippet more than once");
  // The click left the keys in the terminal: an Enter now goes to the
  // device, not to the button, which would send the snippet again.
  if (
    !(await evaluate(
      `document.activeElement?.closest("${SHOWN_SESSION} .xterm") !== null`,
    ))
  )
    fail("a click on a button took the keys off the terminal");
  await pressKey(evaluate, "Enter");
  await sleep(1500);
  if ((await barSends()) !== 1)
    fail("an Enter after the click sent the snippet a second time");
  await screenshot("button-bar");
  step("a snippet pinned on a host showed as a button, and a click sent it");

  await clickOn("[data-button-bar-hide]");
  await until("the bar hidden", async () => !(await exists(bar)));
  if (!(await exists("[data-button-bar-folded] [data-button-bar-show]")))
    fail("a hidden bar has no way back");
  await clickOn("[data-button-bar-show]");
  await until("the bar shown again", () => exists(bar));
  step("the button bar was hidden and shown again");

  // The command guard (#120): a snippet with a line that takes a device
  // down asks first, naming the line, with Cancel focused (the host is not
  // marked production: the preference asks, on by default). Cancelled,
  // nothing is sent. The IOS line that replaces a trunk's VLAN list says
  // what it does (#541).
  writeFileSync(
    file,
    "Guard check: |\n  guard-not-sent\n  reload\n  sw tr al vl 10\n",
  );
  writeFileSync(hostFile, `${hostText}platform: ios\nbuttons: [guard check]\n`);
  await until("the guard check button", () =>
    exists(`${bar} [data-button="guard check"]`),
  );
  await clickOn(`${bar} [data-button="guard check"]`);
  const guarded = await until("the paste question naming the line", () =>
    evaluate(`(() => {
      const card = document.querySelector("${SHOWN_SESSION} [data-paste-confirm]");
      const line = card?.querySelector("[data-guarded-line='2']");
      return line && {
        count: card.querySelector("[data-guarded]").dataset.guarded,
        line: line.querySelector("code").textContent,
        note:
          card
            .querySelector("[data-guarded-line='3'] [data-guarded-note]")
            ?.textContent.includes("replaces the list of allowed VLANs") ?? false,
        focused: document.activeElement?.dataset.paste ?? null,
      };
    })()`),
  );
  if (
    json(guarded) !==
    json({ count: "2", line: "reload", note: true, focused: "cancel" })
  )
    fail(`the guarded line was shown as ${json(guarded)}`);
  await screenshot("guarded-paste");
  await clickOn(`${SHOWN_SESSION} [data-paste=cancel]`);
  await until(
    "the question answered",
    async () => !(await exists(`${SHOWN_SESSION} [data-paste-confirm]`)),
  );
  await sleep(500);
  if ((await screen()).includes("guard-not-sent"))
    fail("a cancelled guarded paste sent a line");
  step(
    "a snippet with reload and a replaced VLAN list asked first, naming the lines, and Cancel sent nothing",
  );

  writeFileSync(hostFile, hostText);
  rmSync(file);
  await until("the bar gone with the pins", async () => !(await exists(bar)));
  // Steps, on the session the parts above left open (its host file is
  // still there, and the test server's shell).
  await snippetSteps({ evaluate, text, screen, type, screenshot, step });
  await recordSteps({ evaluate, screen, type, screenshot, step });
  rmSync(hostFile);
  await showSideView(evaluate, "hosts");
}

/**
 * "Record…" on a session (#162), on the session `snippetSteps` left open
 * (the test server's shell, prompt `test-ssh$`): the menu starts it, the
 * header shows it with Stop and Discard, two commands typed in the
 * terminal become two steps, and Stop opens them as a new unsaved snippet
 * in the steps editor. Nothing is written: Cancel closes it, and the
 * snippets file is still not there.
 */
async function recordSteps({ evaluate, screen, type, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const file = join(workspace, "_snippets.yaml");
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const recordingMark = `${SHOWN_SESSION} [data-recording]`;
  const editor = "[data-view=snippet] [data-snippet-recorded]";
  // The recorded draft's own view: an earlier step leaves another snippet
  // tab open (saved, no steps), and it comes first in the page.
  const draftView = "[data-view=snippet]:has([data-snippet-recorded])";
  const focusTerminal = () =>
    evaluate(
      `document.querySelector(${json(`${SHOWN_SESSION} .xterm textarea`)}).focus()`,
    );
  // A command's answer, then the prompt back, at the end of the screen. The
  // command may start its own line: late output can come after a prompt.
  const answered = (command) => async () =>
    new RegExp(String.raw`(?:\$ |\n)${command}\s+\S+\s+test-ssh\$\s*$`).test(
      (await screen()).trimEnd(),
    );

  await showSessionTab(evaluate, "snip-r1");
  // `snippetSteps` stopped two `later 8` commands whose words still come
  // 8 s later: let them arrive first, so the answers below end the screen.
  await until(
    "the delayed words of the stopped runs",
    async () => /^stay-b\s*$/m.test(await screen()),
    30_000,
  );
  await clickOn(`${SHOWN_SESSION} [data-session-menu]`);
  await until("the session's menu", () => exists("[data-session-actions]"));
  await clickOn("[data-session-action=record]");
  await until("the header saying it records", () => exists(recordingMark));
  if (
    !(await exists(`${recordingMark} [data-recording-stop]`)) ||
    !(await exists(`${recordingMark} [data-recording-discard]`))
  )
    fail("the recording's header has no Stop or Discard");

  // The menu took the keys: the terminal gets them back before typing.
  await focusTerminal();
  await type("size\r");
  await until("the first command answered", answered("size"));
  await focusTerminal();
  await type("term\r");
  await until("the second command answered", answered("term"));
  await screenshot("recording");
  step("Record… showed the recording in the header; two commands were typed");

  await clickOn(`${recordingMark} [data-recording-stop]`);
  await until("the recorded steps in a snippet tab", () => exists(editor));
  if (await exists(recordingMark))
    fail("the header still says it records after Stop");
  const draft = await evaluate(`(() => {
    const view = document.querySelector(${json(draftView)});
    return {
      unsaved: view.hasAttribute("data-unsaved"),
      sends: [...view.querySelectorAll("[data-step-field=send]")].map(
        (input) => input.value,
      ),
      waits: [...view.querySelectorAll("[data-step-field=waitPattern]")].map(
        (input) => input.value,
      ),
      notes: view.querySelectorAll("[data-snippet-recorded-note]").length,
    };
  })()`);
  if (
    !draft.unsaved ||
    draft.notes !== 0 ||
    json(draft.sends) !== json(["size", "term"])
  )
    fail(`the recorded draft is ${json(draft)}`);
  // The wait is the prompt as an escaped pattern (`test\-ssh\$`).
  if (
    draft.waits.some((wait) => !wait.replaceAll("\\", "").includes("test-ssh$"))
  )
    fail(`the recorded waits are not the prompt seen: ${json(draft.waits)}`);
  if (existsSync(file)) fail("the recording wrote the snippets file");
  await screenshot("recorded-draft");
  step(
    "Stop opened the two commands as an unsaved snippet with steps, each waiting for the prompt seen after it",
  );

  await clickOn(`${draftView} [data-snippet-cancel]`);
  await until(
    "the recorded snippet's tab closed",
    async () => !(await exists(draftView)),
  );
  if (existsSync(file)) fail("closing the recorded draft wrote a snippet");
  step("Cancel closed the recorded draft and nothing was written");
}

/**
 * Snippet steps (#73): a snippet with steps, run on the open session of the
 * test server's shell (prompt `test-ssh$`; `later <s> <text>` prompts at
 * once and prints the text <s> seconds later, which keeps a step waiting):
 * Run asks first with the core's preview, Cancel sends nothing, the run
 * ends with its bar's final state; a snippet changed after the preview is
 * refused and nothing is sent; Stop and typing in the terminal end a run,
 * and the key typed is not sent. Each ending is also checked for the bar
 * saying so and for no error shown beside it.
 */
async function snippetSteps({
  evaluate,
  text,
  screen,
  type,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const file = join(workspace, "_snippets.yaml");
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const snippet = (name) => `[data-snippet=${json(name)}]`;
  const written = (name, steps) =>
    writeFileSync(
      file,
      `${name}:\n  steps:\n${steps.map((line) => `    - ${line}`).join("\n")}\n`,
    );
  const rows = () =>
    evaluate(
      `[...document.querySelectorAll("[data-steps-preview] li")].map((li) => li.textContent.trim())`,
    );
  const noError = async (what) => {
    if (await exists("[data-snippet-error]"))
      fail(`${what}: an error is shown: ${await text("[data-snippet-error]")}`);
  };
  const ended = async (kind, name) => {
    await until(`the bar of ${name} ending as ${kind}`, () =>
      exists(`[data-steps-ended=${kind}]`),
    );
    return text("[data-steps-ended]");
  };
  const dismiss = async () => {
    await clickOn("[data-steps-dismiss]");
    await until(
      "the bar dismissed",
      async () => !(await exists("[data-steps-ended]")),
    );
  };
  // Opens the Run question of a snippet, the session's pane under it.
  const asked = async (name) => {
    await showSideView(evaluate, "snippets");
    await clickOn(snippet(name));
    await until(`the question to run ${name}`, () =>
      exists("[data-steps-confirm]"),
    );
  };

  // The session's tab on screen (the part before leaves it there, but
  // snippets go to the session shown: the picture of the first CI failure
  // of this part showed "Open a session to send snippets to it").
  await showSessionTab(evaluate, "snip-r1");

  // The preview, Cancel, then Run to the bar's end.
  written("Smoke steps", [
    '{send: "lines 3", wait: "line 3"}',
    '{send: "size", wait: "x"}',
  ]);
  await showSideView(evaluate, "snippets");
  await until("the stepped snippet in the panel", () =>
    exists(`${snippet("Smoke steps")} [data-snippet-steps]`),
  );
  await asked("Smoke steps");
  const count = await evaluate(
    `document.querySelector("[data-steps-confirm]").dataset.stepsCount`,
  );
  const shown = await rows();
  const expected = [
    "1. Send “lines 3”, wait for “line 3” (up to 30 s)",
    "2. Send “size”, wait for “x” (up to 30 s)",
  ];
  if (count !== "2" || json(shown) !== json(expected))
    fail(`the steps' question shows ${count} steps: ${json(shown)}`);
  if ((await screen()).includes("$ lines 3"))
    fail("a step was sent before Run was clicked");
  await clickOn("[data-steps=cancel]");
  await until(
    "the question closed by Cancel",
    async () => !(await exists("[data-steps-confirm]")),
  );
  if (
    (await screen()).includes("$ lines 3") ||
    (await exists("[data-steps-run]")) ||
    (await exists("[data-steps-ended]"))
  )
    fail("Cancel sent a step or started a run");
  step("a snippet with steps showed its steps first; Cancel sent nothing");

  await asked("Smoke steps");
  await clickOn("[data-steps=run]");
  const done = await ended("finished", "Smoke steps");
  if (!done.includes("Done: every step ran."))
    fail(`the finished bar says ${json(done)}`);
  const shownScreen = await screen();
  if (
    !shownScreen.includes("line 3") ||
    !/\d+x\d+/.test(shownScreen.split("$ size").at(-1) ?? "")
  )
    fail(
      `the steps' output is not on screen: ${json(shownScreen.slice(-200))}`,
    );
  await noError("after a run that finished");
  await screenshot("snippet-steps-done");
  await dismiss();
  step(
    "Run sent each step after the device answered the one before; the bar said it was done, with no error beside it",
  );

  // Stop, and typing: the run ends, nothing more is sent, the key typed
  // is not.
  const longRun = (name, word) =>
    written(name, [
      `{send: "later 8 ${word}", wait: "${word}", timeout: 60}`,
      '"term"',
    ]);
  longRun("Smoke stop", "stay-a");
  await until("the snippet to stop in the panel", () =>
    exists(snippet("Smoke stop")),
  );
  await asked("Smoke stop");
  await clickOn("[data-steps=run]");
  await until("the run's bar", () =>
    exists('[data-steps-run="Smoke stop"][data-steps-step="1"]'),
  );
  await until("the first step sent", async () =>
    (await screen()).includes("$ later 8 stay-a"),
  );
  await clickOn("[data-steps-stop]");
  const stopped = await ended("calledOff", "Smoke stop");
  if (!stopped.includes("Stopped by you"))
    fail(`Stop ended it with ${json(stopped)}`);
  if ((await screen()).includes("$ term")) fail("a step was sent after Stop");
  await noError("after Stop");
  await dismiss();
  step("Stop ended a run at its step, and nothing more was sent");

  longRun("Smoke typing", "stay-b");
  await until("the snippet to interrupt in the panel", () =>
    exists(snippet("Smoke typing")),
  );
  await asked("Smoke typing");
  await clickOn("[data-steps=run]");
  await until("the first step sent", async () =>
    (await screen()).includes("$ later 8 stay-b"),
  );
  await type("x");
  const typed = await ended("calledOff", "Smoke typing");
  if (!typed.includes("as you typed in the session (that key was not sent)"))
    fail(`typing ended it with ${json(typed)}`);
  const afterTyping = await screen();
  if (afterTyping.includes("$ x") || afterTyping.includes("$ term"))
    fail(
      `a key or a step was sent after typing: ${json(afterTyping.slice(-200))}`,
    );
  await noError("after typing");
  await dismiss();
  step(
    "typing in the terminal ended a run; the key typed was not sent, nor any further step",
  );

  // The snippet changed after the preview: Run is refused, nothing sent.
  written("Smoke steps", [
    '{send: "lines 3", wait: "line 3"}',
    '{send: "size", wait: "x"}',
  ]);
  await until("the stepped snippet back in the panel", () =>
    exists(snippet("Smoke steps")),
  );
  await asked("Smoke steps");
  written("Smoke steps", [
    '{send: "lines 4", wait: "line 4"}',
    '{send: "size", wait: "x"}',
  ]);
  await until("the changed first line in the panel", async () =>
    (await text(`${snippet("Smoke steps")} [data-snippet-preview]`)).includes(
      "lines 4",
    ),
  );
  await clickOn("[data-steps=run]");
  await until("the refusal shown beside the snippets", () =>
    exists("[data-snippet-error]"),
  );
  const refusal = await text("[data-snippet-error]");
  if (!refusal.includes("changed since you checked it"))
    fail(`a changed snippet was refused with ${json(refusal)}`);
  if (
    (await screen()).includes("$ lines 4") ||
    (await exists("[data-steps-run]")) ||
    (await exists("[data-steps-ended]"))
  )
    fail("a step ran although the snippet had changed since the preview");
  await clickOn("[data-snippet-error] button");
  await until(
    "the refusal dismissed",
    async () => !(await exists("[data-snippet-error]")),
  );
  step(
    "a snippet changed after its steps were shown was refused, shown beside the snippets, and nothing was sent",
  );

  // A line with a character the host's encoding (windows-1252) cannot hold
  // is refused before any question, and nothing is sent.
  written("Smoke unencodable", ['"echo \u65e5"']);
  await until("the unencodable snippet in the panel", () =>
    exists(snippet("Smoke unencodable")),
  );
  await showSideView(evaluate, "snippets");
  await clickOn(snippet("Smoke unencodable"));
  await until("the unencodable refusal beside the snippets", () =>
    exists("[data-snippet-error]"),
  );
  const unencodable = await text("[data-snippet-error]");
  if (!unencodable.includes("U+65E5"))
    fail(`an unencodable line was refused with ${json(unencodable)}`);
  if (
    (await exists("[data-steps-confirm]")) ||
    (await exists("[data-steps-run]")) ||
    (await screen()).includes("$ echo")
  )
    fail("an unencodable line was asked about or sent");
  await clickOn("[data-snippet-error] button");
  await until(
    "the unencodable refusal dismissed",
    async () => !(await exists("[data-snippet-error]")),
  );
  step(
    "a line with a character the host's encoding cannot hold was refused naming it, with no question and nothing sent",
  );

  // A value kept from the output fills a later line, and a step whose
  // condition does not hold is skipped (#162); the preview says both.
  written("Smoke keep", [
    "{send: size, wait: '/x\\d+\\s/', capture: {rows: '/x(\\d+)/'}}",
    "{send: 'later 0 kept-{{rows}}', wait: '/kept-\\d+/'}",
    "{send: size, wait: x, unless: kept-}",
  ]);
  await until("the snippet that keeps a value in the panel", () =>
    exists(snippet("Smoke keep")),
  );
  await asked("Smoke keep");
  const keepRows = await rows();
  const keepExpected = [
    "1. Send “size”, wait for “/x\\d+\\s/” (up to 30 s); then keep {{rows}} from “/x(\\d+)/”",
    "2. Send “later 0 kept-{{rows}}”, wait for “/kept-\\d+/” (up to 30 s) ({{rows}} kept from the device, filled as it runs)",
    "3. Unless the last output showed “kept-”: send “size”, wait for “x” (up to 30 s)",
  ];
  if (json(keepRows) !== json(keepExpected))
    fail(`the steps' question shows ${json(keepRows)}`);
  await clickOn("[data-steps=run]");
  const kept = await ended("finished", "Smoke keep");
  if (!kept.includes("Done: every step ran."))
    fail(`the run that keeps a value ended with ${json(kept)}`);
  const keptScreen = await screen();
  const rowsShown = /\d+x(\d+)/.exec(keptScreen.split("$ size").at(-1) ?? "");
  if (!rowsShown || !keptScreen.includes(`$ later 0 kept-${rowsShown[1]}`))
    fail(
      `the kept value did not fill the next line: ${json(keptScreen.slice(-300))}`,
    );
  if ((keptScreen.split("kept-").at(-1) ?? "").includes("$ size"))
    fail("a step whose condition did not hold was sent");
  await noError("after a run that kept a value");
  await dismiss();
  step(
    "a value kept from a step's output filled the next line, and a step whose condition did not hold was skipped; the question showed both",
  );

  rmSync(file);
  await until(
    "the stepped snippets gone from the panel",
    async () => !(await exists("[data-snippet]")),
  );
}

/**
 * Web links: links set on a folder and on the host are offered beside its
 * ways in, filled from its fields; clicking one hands the URL to the
 * browser (recorded in `openedLinks` here, through ENODIX_WEB_LINKS_TO),
 * and a link that is not http/https, or lacks a field, is refused with a
 * message and nothing opened.
 */
export async function webLinks({ evaluate, text, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const opened = () =>
    existsSync(openedLinks)
      ? readFileSync(openedLinks, "utf8").split("\n").filter(Boolean)
      : [];
  const hostFile = join(workspace, "Firewalls", "fw-r1.yaml");
  const link = (name) => `.side [data-web-link="${name}"]`;
  const error = () => text(".side [data-web-link-error]");

  mkdirSync(join(workspace, "Firewalls"), { recursive: true });
  writeFileSync(
    join(workspace, "Firewalls", "_folder.yaml"),
    [
      "web_links:",
      "  GUI: https://{{address}}:8443/",
      "  Explorer: 'file:///C:/Windows/explorer.exe'",
      "  Controller: https://{{custom.controller}}/",
      "",
    ].join("\n"),
  );
  writeFileSync(hostFile, "address: 192.0.2.10\n");
  const folderRow = 'nav button[data-item=folder][data-path="Firewalls"]';
  await until("the Firewalls folder in the tree", () => exists(folderRow));
  await expandFolder(evaluate, folderRow);
  const hostRow = 'nav [data-host="Firewalls/fw-r1.yaml"]';
  await until("fw-r1 in the tree", () => exists(hostRow));
  await clickOn(hostRow);
  await showDetails(evaluate);
  await until("fw-r1 in the side panel", async () =>
    (await text(".side h2")).includes("fw-r1"),
  );

  // The CLI ways in and the web links, side by side.
  const waysIn = () =>
    evaluate(`[...document.querySelectorAll(".side [data-ways-in] :is([data-connect], [data-web-link])")].map(
      (b) => b.dataset.connect ?? "link:" + b.dataset.webLink + (b.dataset.refused === undefined ? "" : " (refused)"),
    ).join(", ")`);
  const expectedWays =
    "default, telnet, link:GUI, link:Explorer (refused), link:Controller (refused)";
  await until(
    `the ways in to be ${expectedWays}`,
    async () => (await waysIn()) === expectedWays,
  );
  const title = await evaluate(
    `document.querySelector(${json(link("GUI"))}).title`,
  );
  if (title !== "Open https://192.0.2.10:8443/ in the browser") {
    fail(`the GUI link's title: ${title}`);
  }
  await screenshot("web-links");
  step("the side panel offers SSH, telnet, serial and the web links together");

  // A click opens the filled URL in the browser.
  await clickOn(link("GUI"));
  await until(
    "the GUI link opened",
    () => json(opened()) === json(["https://192.0.2.10:8443/"]),
  );
  step("clicking a web link opens its filled URL in the browser");

  // Not http/https, or a field without a value: refused with a message.
  await clickOn(link("Explorer"));
  await until("the refused file: link's message", async () =>
    (await error()).includes(
      "Explorer was not opened: only http and https links are opened, not file",
    ),
  );
  await clickOn(link("Controller"));
  await until("the refused Controller link's message", async () =>
    (await error()).includes(
      "Controller was not opened: the host has no value for custom.controller",
    ),
  );
  await sleep(300);
  if (opened().length !== 1) fail(`refused links were opened: ${opened()}`);
  step("links that are not http/https, or lack a field, are refused");

  // A link added on the host in the host editor (saved with Save), then
  // the host's own GUI link replacing the folder's (in its place) and a
  // field filling the controller's.
  await openHostEditor(evaluate);
  await evaluate(`(() => {
    const form = document.querySelector(${json(`${HOST_EDITOR} form:has([name=new-link-name])`)});
    for (const [name, value] of Object.entries({
      "new-link-name": "Grafana",
      "new-link-url": "https://grafana.example.net/d/{{name}}",
    })) {
      const input = form.querySelector("[name=" + name + "]");
      input.value = value;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    form.requestSubmit();
  })()`);
  await saveHostEdits(evaluate);
  await closeHostEditor(evaluate);
  await until("the Grafana link on the host", () => exists(link("Grafana")));
  if (!readFileSync(hostFile, "utf8").includes("Grafana:")) {
    fail(`the host file lacks the link: ${readFileSync(hostFile, "utf8")}`);
  }
  await clickOn(link("Grafana"));
  await until(
    "the Grafana link opened",
    () => opened().at(-1) === "https://grafana.example.net/d/fw-r1",
  );
  writeFileSync(
    hostFile,
    [
      "address: 192.0.2.10",
      "web_links:",
      "  GUI: https://{{address}}/login",
      "  Grafana: https://grafana.example.net/d/{{name}}",
      "custom:",
      "  controller: ctl.example.net",
      "",
    ].join("\n"),
  );
  const merged =
    "default, telnet, link:GUI, link:Explorer (refused), link:Controller, link:Grafana";
  await until(
    `the ways in to be ${merged}`,
    async () => (await waysIn()) === merged,
  );
  await clickOn(link("GUI"));
  await until(
    "the host's own GUI link opened",
    () => opened().at(-1) === "https://192.0.2.10/login",
  );
  await clickOn(link("Controller"));
  await until(
    "the Controller link opened",
    () => opened().at(-1) === "https://ctl.example.net/",
  );
  step("host links merge with the folder's and are filled from its fields");

  // The page is never shown inside the app.
  if (await exists("iframe, webview, embed, object")) {
    fail("a web page is embedded in the app");
  }
  step("no web page is embedded in the app");
}

/**
 * Environment marking and paste safety: a production host's session has a
 * red tab and border; with the multi-line confirmation turned off, a
 * multi-line paste or snippet into it still asks (showing the text and line
 * count; Cancel sends nothing), and its lines go out the folder's paste
 * line delay apart; a lab host's session is marked lab and, with the
 * confirmation off, takes a multi-line paste at once.
 */
export async function pasteSafety({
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
  const preferencesFile = join(appData, "preferences.yaml");
  // `later 0 <text>` prints the text, before or after the next prompt.
  const ran = async (marker) =>
    new RegExp(`(^|\\n|\\$ )${marker}\\s*(\\n|$)`).test(await screen());
  const confirmation = () =>
    evaluate(`(() => {
      const card = document.querySelector("${SHOWN_SESSION} [data-paste-confirm]");
      return card && {
        environment: card.dataset.pasteConfirm,
        lines: card.querySelector("[data-paste-lines]").dataset.pasteLines,
        text: card.querySelector("[data-paste-text]").textContent.replace(/\\r\\n/g, "\\n"),
      };
    })()`);
  const connectTo = async (id, name) => {
    const folder = id.includes("/") ? id.slice(0, id.lastIndexOf("/")) : "";
    if (folder) {
      const row = `nav button[data-item=folder][data-path="${folder}"]`;
      await until(`the ${folder} folder in the tree`, () => exists(row));
      await expandFolder(evaluate, row);
    }
    const button = `[data-host="${id}"]`;
    await until(`${name} in the tree`, () => exists(button));
    await doubleClick(button);
    await until("the credentials prompt", async () =>
      (await text("main h2")).includes(name),
    );
    await fillForm({ username: USERNAME, password: PASSWORD });
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the shell prompt", async () =>
      (await screen()).includes("test-ssh$"),
    );
  };

  mkdirSync(join(workspace, "Prod"), { recursive: true });
  writeFileSync(
    join(workspace, "Prod", "_folder.yaml"),
    "environment: production\npaste_line_delay: 400\n",
  );
  writeFileSync(
    join(workspace, "Prod", "prod-r1.yaml"),
    `address: 127.0.0.1\nport: ${SSH_PORT}\n`,
  );
  writeFileSync(
    join(workspace, "lab-r9.yaml"),
    `address: 127.0.0.1\nport: ${SSH_PORT}\nenvironment: lab\n`,
  );
  const savedClipboard = readClipboard();
  try {
    // The tree shows each host's environment before connecting: a line of
    // its own style, and the word where the line starts.
    await until("the lab host's mark in the tree", () =>
      exists('[data-host="lab-r9.yaml"] [data-host-environment=lab]'),
    );
    if (await exists('nav button[data-item=folder][data-path="Prod"]'))
      await expandFolder(
        evaluate,
        'nav button[data-item=folder][data-path="Prod"]',
      );
    await until("the production host's line and word in the tree", () =>
      evaluate(`(() => {
        const row = document.querySelector('[data-host="Prod/prod-r1.yaml"][data-environment=production]');
        const line = row?.querySelector(".env-line.production[data-host-environment=production]");
        return !!line && line.getBoundingClientRect().width === 3 && row.textContent.includes("production");
      })()`),
    );
    step("the tree shows each host's environment");
    // Turned off: from now on only production hosts ask.
    await openPreferences(evaluate);
    await evaluate(`(() => {
      const field = document.querySelector("[data-view=preferences] [name=preference-confirm-multi-line-paste]");
      field.checked = false;
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until("the confirmation switch saved", () =>
      /confirm_multi_line_paste: false/.test(
        readFileSync(preferencesFile, "utf8"),
      ),
    );
    await closePreferences(evaluate);
    step("the multi-line paste confirmation was turned off in the preferences");

    // A production session: a red tab and a terminal with their solid line,
    // and the red frame once another pane is open and this one has the keys.
    await connectTo("Prod/prod-r1.yaml", "prod-r1");
    const tab = await evaluate(
      `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
    );
    const marks = await evaluate(`(() => {
      const tab = document.querySelector('[data-tab-bar] [data-tab="${tab}"]');
      const session = document.querySelector("${SHOWN_SESSION} .session");
      const line = session.querySelector("[data-session-line=production]");
      return {
        tab: tab.dataset.environment,
        label: !!tab.querySelector("[data-tab-production]"),
        tabBackground: getComputedStyle(tab).backgroundColor,
        badge: session.querySelector("[data-environment-badge]")?.dataset.environmentBadge,
        line: line && getComputedStyle(line).width,
        lineColor: line && getComputedStyle(line).backgroundColor,
        framed: !!document.querySelector("[data-production-frame].on"),
      };
    })()`);
    if (
      marks.tab !== "production" ||
      !marks.label ||
      marks.badge !== "production" ||
      marks.line !== "3px" ||
      marks.framed ||
      !/^rgb\((226, 101, 92|176, 51, 42)\)$/.test(marks.lineColor) ||
      marks.tabBackground === "rgba(0, 0, 0, 0)"
    ) {
      fail(`the production session is not marked: ${json(marks)}`);
    }
    await checkHeaderLine(evaluate, SHOWN_SESSION, [
      "[data-environment-badge=production]",
    ]);
    await screenshot("production-session");
    step("a production session has a red tab and its solid line");

    // With another pane open, the production pane has its red frame while it
    // has the keys, and the terminal keeps its size.
    const framed = () =>
      evaluate(`(() => {
        const frame = document.querySelector("[data-production-frame]");
        return !!frame && getComputedStyle(frame).display !== "none";
      })()`);
    const size = () =>
      evaluate(`(() => {
        const { cols, rows } = document.querySelector('.slot[data-tab="${tab}"] .terminal').xterm;
        return cols + "x" + rows;
      })()`);
    const focusTerminal = () =>
      evaluate(
        `document.querySelector("${SHOWN_SESSION} .xterm-helper-textarea").focus()`,
      );
    const ownBar = `document.querySelector('[data-tab-bar] [data-tab="${tab}"]').closest("[data-tab-bar]")`;
    const panes = () =>
      evaluate(`document.querySelectorAll("[data-tab-bar]").length`);
    // The session goes to the new pane and keeps the keys.
    await paneTool(evaluate, ownBar, "split-down", "production");
    await until(
      "the production session in a framed pane of its own",
      async () => (await panes()) === 2 && (await framed()),
    );
    await clickOn(
      `[data-tab-bar] [role=tab][aria-selected=true]:not([data-tab="${tab}"])`,
    );
    await until(
      "the production pane without the keys and without the frame",
      async () => !(await framed()),
    );
    await sleep(500);
    const sizeAtRest = await size();
    await clickOn(`[data-tab-bar] [data-tab="${tab}"]`);
    await until("the frame round the production pane", framed);
    await sleep(500);
    const sizeFramed = await size();
    if (sizeAtRest !== sizeFramed)
      fail(`the frame made the terminal ${sizeFramed}, not ${sizeAtRest}`);
    await screenshot("production-frame");
    await focusTerminal();
    const typing = await text("[data-status-session]");
    if (typing !== "Typing goes to prod-r1")
      fail(`the status line says ${json(typing)}`);
    await paneTool(evaluate, ownBar, "close-pane", "production");
    await until(
      "one pane, unframed",
      async () => (await panes()) === 1 && !(await framed()),
    );
    await focusTerminal();
    step(
      "the production pane has a red frame while it has the keys among several, and its terminal kept its size",
    );

    // A multi-line paste still asks on production; Cancel sends nothing.
    writeClipboard("later 0 prod-one\nlater 0 prod-two\n");
    await pasteKeys();
    const asked = await until(
      "the production paste confirmation",
      confirmation,
    );
    const expected = {
      environment: "production",
      lines: "2",
      text: "later 0 prod-one\nlater 0 prod-two\n",
    };
    if (json(asked) !== json(expected)) {
      fail(`the production paste confirmation shows ${json(asked)}`);
    }
    if (!(await framed()))
      fail("no frame round a production pane asked about a paste");
    await screenshot("production-paste");
    await clickOn(`${SHOWN_SESSION} [data-paste=cancel]`);
    await until("the confirmation gone", async () => !(await confirmation()));
    await sleep(800);
    if ((await ran("prod-one")) || (await ran("prod-two"))) {
      fail("a cancelled paste reached the device");
    }
    step(
      "a multi-line paste into production asked even with it turned off; Cancel sent nothing",
    );

    // One line with its line break asks on production too (#113): it
    // would run the moment it was pasted.
    writeClipboard("later 0 prod-solo\n");
    await pasteKeys();
    const solo = await until(
      "the one-line production paste question",
      confirmation,
    );
    if (
      json(solo) !==
      json({
        environment: "production",
        lines: "1",
        text: "later 0 prod-solo\n",
      })
    ) {
      fail(`the one-line production paste question shows ${json(solo)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste=cancel]`);
    await until("the confirmation gone", async () => !(await confirmation()));
    await sleep(800);
    if (await ran("prod-solo"))
      fail("a cancelled one-line paste reached the device");
    step(
      "one line with its line break asked on production; Cancel sent nothing",
    );

    writeClipboard("later 0 prod-one\nlater 0 prod-two\n");

    // Confirmed: the lines go out one by one, the folder's 400 ms apart.
    await pasteKeys();
    await until("the production paste confirmation", confirmation);
    const started = Date.now();
    await clickOn(`${SHOWN_SESSION} [data-paste=send]`);
    await until("the first pasted line run", () => ran("prod-one"));
    await until("the second pasted line run", () => ran("prod-two"));
    const took = Date.now() - started;
    if (took < 400) fail(`two lines 400 ms apart arrived in ${took} ms`);
    step(
      `the confirmed paste went out line by line, ${took} ms for two lines (delay 400 ms)`,
    );

    // A paste in flight shows a bar that names it and counts the lines
    // sent, and Stop ends it: the lines after it are never sent (#115).
    writeClipboard(
      Array.from({ length: 10 }, (_, i) => `later 0 stop-${i + 1}\n`).join(""),
    );
    await pasteKeys();
    await until("the production paste confirmation", confirmation);
    await clickOn(`${SHOWN_SESSION} [data-paste=send]`);
    const progress = await until("the paste bar", () =>
      evaluate(`(() => {
        const bar = document.querySelector("${SHOWN_SESSION} [data-paste-run]");
        return bar && { total: bar.dataset.pasteTotal, text: bar.textContent };
      })()`),
    );
    if (
      progress.total !== "10" ||
      !/of 10 lines sent/.test(progress.text) ||
      !progress.text.includes("later 0 stop-1") ||
      !progress.text.includes("Typing stops it")
    ) {
      fail(`the paste bar shows ${json(progress)}`);
    }
    await until("the first line of the stopped paste run", () => ran("stop-1"));
    await clickOn(`${SHOWN_SESSION} [data-paste-stop]`);
    await until(
      "the paste bar gone",
      async () => !(await exists(`${SHOWN_SESSION} [data-paste-run]`)),
    );
    await sleep(1500);
    if (await ran("stop-10")) fail("a stopped paste went on to its last line");
    step("a paste in flight showed its bar with the lines sent; Stop ended it");

    // A multi-line snippet into production goes through the same question.
    const snippetsFile = join(workspace, "_snippets.yaml");
    writeFileSync(
      snippetsFile,
      'Prod lines: "later 0 snip-prod-1\\nlater 0 snip-prod-2\\n"\n',
    );
    await showSideView(evaluate, "snippets");
    await until("the snippet in the panel", () =>
      exists('[data-snippet="Prod lines"]'),
    );
    await clickOn('[data-snippet="Prod lines"]');
    const snippetAsked = await until(
      "the snippet's paste confirmation",
      confirmation,
    );
    if (
      snippetAsked.environment !== "production" ||
      snippetAsked.lines !== "2" ||
      snippetAsked.text !== "later 0 snip-prod-1\nlater 0 snip-prod-2\n"
    ) {
      fail(`the snippet's confirmation shows ${json(snippetAsked)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste=send]`);
    await until(
      "the snippet's lines run",
      async () => (await ran("snip-prod-1")) && (await ran("snip-prod-2")),
    );
    rmSync(snippetsFile);
    await showSideView(evaluate, "hosts");
    step("a multi-line snippet sent to production asked first");

    // A lab session: marked lab, and the paste goes out at once.
    await connectTo("lab-r9.yaml", "lab-r9");
    const labMarks = await evaluate(`(() => {
      const tab = document.querySelector('[data-tab-bar] [data-tab="' + document.querySelector("${SHOWN_SESSION}").dataset.tab + '"]');
      const session = document.querySelector("${SHOWN_SESSION} .session");
      return {
        tab: tab.dataset.environment,
        label: !!tab.querySelector("[data-tab-production]"),
        line: session.querySelector("[data-session-line]")?.dataset.sessionLine,
      };
    })()`);
    if (json(labMarks) !== json({ tab: "lab", label: false, line: "lab" })) {
      fail(`the lab session is marked ${json(labMarks)}`);
    }
    writeClipboard("later 0 lab-one\nlater 0 lab-two\n");
    await pasteKeys();
    await until(
      "the lab paste run",
      async () => (await ran("lab-one")) && (await ran("lab-two")),
    );
    if (await confirmation()) fail("the lab paste asked though turned off");
    await screenshot("lab-session");
    step("a lab session is marked lab and took a multi-line paste at once");

    // At the default line delay (0) and no wait for the prompt, a long
    // paste is in flight line by line too (#353): its bar shows, and Stop
    // ends it there; the lines after it are never sent.
    const FAST = 5000;
    writeClipboard(
      Array.from({ length: FAST }, (_, i) => `later 0 fast-${i + 1}\n`).join(
        "",
      ),
    );
    await pasteKeys();
    const fast = await until("the paste bar at delay 0", () =>
      evaluate(`(() => {
        const bar = document.querySelector("${SHOWN_SESSION} [data-paste-run]");
        return bar && { total: bar.dataset.pasteTotal };
      })()`),
    );
    if (fast.total !== String(FAST)) {
      fail(`the paste bar at delay 0 shows ${json(fast)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste-stop]`);
    await until(
      "the paste bar gone after Stop at delay 0",
      async () => !(await exists(`${SHOWN_SESSION} [data-paste-run]`)),
    );
    await until("the stopped paste's note", async () =>
      new RegExp(`Paste stopped: \\d+ of ${FAST} lines were sent`).test(
        await screen(),
      ),
    );
    await sleep(1500);
    if (await ran(`fast-${FAST}`))
      fail("a paste stopped at delay 0 went on to its last line");
    step(
      `a paste of ${FAST} lines at the default line delay showed its bar, and Stop ended it`,
    );

    // Control characters show as marks and ask on any host (#114).
    writeClipboard("later 0 lab-ctl\u0008\u0008\n");
    await pasteKeys();
    const marked = await until("the control characters question", () =>
      evaluate(`(() => {
        const card = document.querySelector("${SHOWN_SESSION} [data-paste-confirm]");
        return card && {
          text: card.querySelector("[data-paste-text]").textContent.replace(/\\r\\n/g, "\\n"),
          says: !!card.querySelector("[data-paste-controls]"),
        };
      })()`),
    );
    if (json(marked) !== json({ text: "later 0 lab-ctl^H^H\n", says: true })) {
      fail(`the control characters question shows ${json(marked)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste=cancel]`);
    await until("the confirmation gone", async () => !(await confirmation()));
    await sleep(500);
    if (await ran("lab-ctl"))
      fail("a cancelled paste with control characters reached the device");
    step(
      "a paste with control characters showed ^H marks and asked on a lab host",
    );

    // A long paste keeps what made it ask in view (#255): the lines with
    // control characters named, the line count and the buttons on screen
    // without scrolling the card, however far down those lines are.
    const LONG = 400;
    writeClipboard(
      Array.from({ length: LONG }, (_, i) =>
        i + 1 === 390
          ? "later 0 long-esc\u001b[2K\n"
          : i + 1 === 395
            ? "later 0 long-\u202eboth\n"
            : `later 0 long-${i + 1}\n`,
      ).join(""),
    );
    await pasteKeys();
    const long = await until("the long paste's question", () =>
      evaluate(`(() => {
        const card = document.querySelector("${SHOWN_SESSION} [data-paste-confirm]");
        if (!card) return null;
        const inView = (element) => {
          if (!element) return false;
          const box = element.getBoundingClientRect();
          const of = card.getBoundingClientRect();
          return box.height > 0 && box.top >= of.top - 1 &&
            box.bottom <= of.bottom + 1 && box.top >= 0 &&
            box.bottom <= window.innerHeight;
        };
        const named = [...card.querySelectorAll("[data-paste-control-line]")];
        return {
          lines: card.querySelector("[data-paste-lines]").dataset.pasteLines,
          count: card.querySelector("[data-paste-controls]")?.dataset.pasteControls,
          named: named.map((line) => line.textContent.trim()),
          shown: [
            card.querySelector("h2"),
            ...named,
            card.querySelector("[data-paste=send]"),
            card.querySelector("[data-paste=cancel]"),
          ].every(inView),
          cardScrolls: card.scrollHeight > card.clientHeight + 1 ||
            card.parentElement.scrollTop > 0,
        };
      })()`),
    );
    const longExpected = {
      lines: String(LONG),
      count: "2",
      named: ["Line 390: ^[ (U+001B)", "Line 395: U+202E"],
      shown: true,
      cardScrolls: false,
    };
    if (json(long) !== json(longExpected)) {
      fail(`the long paste's question shows ${json(long)}`);
    }
    await clickOn(`${SHOWN_SESSION} [data-paste=cancel]`);
    await until("the confirmation gone", async () => !(await confirmation()));
    await sleep(500);
    if (await ran("long-1"))
      fail("a cancelled long paste with control characters reached the device");
    step(
      `a paste of ${LONG} lines named its lines with control characters, the line count and the buttons in view`,
    );
  } finally {
    writeClipboard(savedClipboard);
  }
}

/**
 * Themes (following the system, then chosen), the terminal font and its
 * size (dialog, shortcuts, Ctrl+scroll), the scrollback length and search,
 * and copy and paste (shortcuts, copy-on-select, right-click paste). Runs
 * in the shown session of the tabs part; the system clipboard is used and
 * restored after.
 */
export async function terminalComforts({
  evaluate,
  centreOf,
  mouse,
  devtools,
  type,
  screen,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const CTRL = 2;
  const SHIFT = 8;
  const press = async (key, code, windowsVirtualKeyCode, modifiers = 0) => {
    const event = { key, code, windowsVirtualKeyCode, modifiers };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      ...event,
    });
    await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  // This session's terminal, also while the Preferences pane is active.
  const sessionTab = await evaluate(
    `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
  );
  const terminal = `document.querySelector('.slot[data-tab="${sessionTab}"] .terminal').xterm`;
  const option = (name) => evaluate(`${terminal}.options.${name}`);
  const pageTheme = () => evaluate("document.documentElement.dataset.theme");
  const preferencesFile = () =>
    existsSync(join(appData, "preferences.yaml"))
      ? readFileSync(join(appData, "preferences.yaml"), "utf8")
      : "";
  const emulateSystem = (scheme, contrastTheme = false) =>
    devtools.send("Emulation.setEmulatedMedia", {
      features: [
        { name: "prefers-color-scheme", value: scheme },
        { name: "forced-colors", value: contrastTheme ? "active" : "none" },
      ],
    });
  // Preferences open as a tab (#68), dragged here into a pane of its own
  // beside the terminal, so that each change shows on that terminal at once.
  const openPreferencesBeside = async ({ shortcuts = false } = {}) => {
    await openPreferences(evaluate);
    if (shortcuts) {
      // A view tab: its icon, no connection dot or state.
      const look = await evaluate(`(() => {
        const tab = document.querySelector("[data-tab-view=preferences]");
        return {
          state: tab.dataset.tabState ?? null,
          icon: !!tab.querySelector(".view-icon svg"),
          dot: !!tab.querySelector(".state-mark"),
          name: tab.querySelector("[data-tab-name]").textContent,
        };
      })()`);
      if (
        look.state !== null ||
        !look.icon ||
        look.dot ||
        look.name !== "Settings"
      )
        fail(`the Preferences tab looks like a session's: ${json(look)}`);
      // The tab shortcuts work on it: move, next, previous.
      const order = () =>
        evaluate(`(() => {
          const bar = document.querySelector("[data-tab-view=preferences]").closest("[data-tab-bar]");
          return [...bar.querySelectorAll("[data-tab]")].map((tab) => tab.dataset.tabView ?? tab.dataset.tab);
        })()`);
      const before = (await order()).indexOf("preferences");
      if (before < 1)
        fail("the Preferences tab did not open after the sessions");
      await press("PageUp", "PageUp", 33, CTRL | SHIFT);
      await until(
        "the Preferences tab moved left (Ctrl+Shift+PageUp)",
        async () => (await order()).indexOf("preferences") === before - 1,
      );
      const viewShown = () =>
        evaluate(
          `!!document.querySelector(".slot[data-view-slot=preferences][data-view-active]")`,
        );
      await press("PageDown", "PageDown", 34, CTRL);
      await until(
        "the next tab (Ctrl+PageDown)",
        async () => !(await viewShown()),
      );
      await press("PageUp", "PageUp", 33, CTRL);
      await until("back to Preferences (Ctrl+PageUp)", viewShown);
      await press("PageDown", "PageDown", 34, CTRL | SHIFT);
      await until(
        "the Preferences tab moved back (Ctrl+Shift+PageDown)",
        async () => (await order()).indexOf("preferences") === before,
      );
    }
    // Two tabs in one pane already fold the tools at 800 px (#100).
    const twoTabs = await foldedToolEntries(
      evaluate,
      `document.querySelector("[data-tab-view=preferences]").closest("[data-tab-bar]")`,
      "the Preferences tab's pane",
    );
    if (
      JSON.stringify(twoTabs) !==
      JSON.stringify(["new-tab", "join-pane", "split-right", "split-down"])
    )
      fail(`the folded actions of one pane: ${JSON.stringify(twoTabs)}`);
    await paneTool(
      evaluate,
      `document.querySelector("[data-tab-view=preferences]").closest("[data-tab-bar]")`,
      "split-right",
      "the Preferences tab's pane",
    );
    await until("Preferences split into a pane of their own", () =>
      evaluate(
        `document.querySelector("[data-tab-view=preferences]").closest("[data-tab-bar]").querySelectorAll("[data-tab]").length === 1`,
      ),
    );
    // The terminal's tab, shown again in its own pane (beside).
    await mouseClick(evaluate, `[data-tab-bar] [data-tab="${sessionTab}"]`);
    await until("Preferences in a pane of their own, beside the terminal", () =>
      evaluate(`(() => {
        const view = document.querySelector(".slot[data-view-slot=preferences]");
        const session = document.querySelector('.slot[data-tab="${sessionTab}"]');
        return !!view && !view.hidden && !session.hidden &&
          view.dataset.pane !== session.dataset.pane;
      })()`),
    );
  };
  // Sets a preferences field as the user does, then leaves it (change).
  const setPreference = (name, value) =>
    evaluate(`(() => {
      const field = document.querySelector("[data-view=preferences] [name=${name}]");
      if (field.type === "checkbox") field.checked = ${json(value)};
      else field.value = ${json(value)};
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  /** Closes the Preferences tab; its pane goes, and the terminal's pane is
   * active again. */
  const closePreferencesBeside = async ({ shortcut = false } = {}) => {
    if (shortcut) {
      // Ctrl+Shift+W closes it like any tab.
      await mouseClick(evaluate, `[data-tab-view=preferences]`);
      await until("the Preferences pane active", () =>
        evaluate(
          `!!document.querySelector(".slot[data-view-slot=preferences][data-view-active]")`,
        ),
      );
      await press("W", "KeyW", 87, CTRL | SHIFT);
      // Gone before closePreferences looks for its close button.
      await until(
        "the Preferences tab closed by Ctrl+Shift+W",
        async () =>
          !(await evaluate(
            `!!document.querySelector("[data-tab-view=preferences]")`,
          )),
      );
    }
    await closePreferences(evaluate);
    await until("the terminal's pane active again", () =>
      evaluate(
        `!!document.querySelector('${SHOWN_SESSION}[data-tab="${sessionTab}"]')`,
      ),
    );
  };
  /** Picks a theme by its card, with the mouse. */
  const chooseTheme = async (kind, theme) => {
    const card = `[data-view=preferences] label:has(> [name=preference-${kind}-theme][value=${theme}])`;
    await mouseClick(evaluate, card);
  };
  const savedClipboard = readClipboard();

  try {
    // The theme follows the system by default, live.
    await emulateSystem("light");
    await until(
      "the light theme from the system",
      async () =>
        (await pageTheme()) === "light" &&
        (await option("theme.background")) === "#fbfbfa",
    );
    await screenshot("theme-light");
    await emulateSystem("dark");
    await until(
      "the dark theme from the system",
      async () =>
        (await pageTheme()) === "dark" &&
        (await option("theme.background")) === "#161818",
    );
    step("the theme followed the system setting, live");

    // A contrast theme of the system makes every ground the same: what is
    // selected has the one it keeps for that (#705).
    await emulateSystem("dark", true);
    await until("the shown tab stands out in a contrast theme", () =>
      evaluate(`(() => {
        const ground = (e) => getComputedStyle(e).backgroundColor;
        const probe = document.createElement("i");
        probe.style.cssText = "forced-color-adjust: none; background: Highlight";
        document.body.append(probe);
        const selected = ground(probe);
        probe.remove();
        const tabs = [...document.querySelectorAll("[data-tab-bar] [aria-selected=true]")];
        return tabs.length > 0 && selected !== ground(document.body) &&
          tabs.every((tab) => ground(tab) === selected);
      })()`),
    );
    await emulateSystem("dark");
    step("in a contrast theme the shown tab has the colour of a selection");

    // A chosen theme wins over the system's, and is saved.
    await openPreferencesBeside({ shortcuts: true });
    await setPreference("preference-theme", "light");
    await until(
      "the light theme chosen, on the terminal beside",
      async () =>
        (await pageTheme()) === "light" &&
        (await option("theme.background")) === "#fbfbfa" &&
        /theme: light/.test(preferencesFile()),
    );
    const colours = await evaluate(
      `getComputedStyle(document.documentElement).backgroundColor`,
    );
    if (colours !== "rgb(236, 238, 238)") {
      fail(`the page is not light: ${colours}`);
    }
    step("choosing the light theme applied it to the whole app and saved it");

    // Another light theme, on the page and in the terminal; each is told
    // apart, and every one of them reads.
    await chooseTheme("light", "fog");
    await until(
      "the Fog theme, on the terminal beside",
      async () =>
        (await evaluate(`document.documentElement.dataset.palette`)) ===
          "fog" &&
        (await option("theme.background")) === "#d6d9da" &&
        /light_theme: fog/.test(preferencesFile()),
    );
    await screenshot("theme-fog");
    await chooseTheme("light", "daylight");
    await until(
      "Daylight again",
      async () => (await option("theme.background")) === "#fbfbfa",
    );
    await checkContrast(evaluate, "Preferences beside a terminal", {
      everyTheme: true,
    });
    step("another theme changed the page and the terminal at once");

    // The search leaves only what has the words typed; a section's name at
    // the side (or its entry in the palette) goes to it.
    const searchSettings = (words) =>
      evaluate(`(() => {
        const field = document.querySelector("[data-view=preferences] [name=settings-search]");
        field.focus();
        field.value = ${JSON.stringify(words)};
        field.dispatchEvent(new Event("input", { bubbles: true }));
      })()`);
    const settingsShown = () =>
      evaluate(
        `[...document.querySelectorAll("[data-view=preferences] [data-settings-section]")]
          .filter((part) => part.checkVisibility())
          .map((part) => part.dataset.settingsSection).join(" ")`,
      );
    await searchSettings("right click paste");
    await until(
      "only the section with the setting looked for",
      async () => (await settingsShown()) === "terminal",
    );
    await screenshot("settings-search");
    await searchSettings("");
    await until("every section again", async () =>
      /^appearance terminal keys .*approvals/.test(await settingsShown()),
    );
    await press("k", "KeyK", 75, CTRL);
    await until("the palette", () =>
      evaluate(`!!document.querySelector("input[name=palette-query]")`),
    );
    await paletteChoose(
      evaluate,
      "Settings: Updates",
      "[data-palette-command=settings-updates]",
    );
    await until("the page at its updates", () =>
      evaluate(`(() => {
        const view = document.querySelector("[data-view=preferences]").getBoundingClientRect();
        const part = document.querySelector("[data-settings-section=updates]").getBoundingClientRect();
        return part.top >= view.top - 1 && part.bottom <= view.bottom + 1;
      })()`),
    );
    step("the settings were searched, and opened at a section");

    // The whole window larger, and as it was.
    const widthBefore = await evaluate("window.innerWidth");
    await setPreference("preference-interface-size", "125");
    await until(
      "a larger interface",
      async () =>
        (await evaluate("window.innerWidth")) < widthBefore * 0.9 &&
        /interface_size: 125/.test(preferencesFile()),
    );
    await setPreference("preference-interface-size", "100");
    await until(
      "the interface as it was",
      async () => (await evaluate("window.innerWidth")) === widthBefore,
    );
    step("the interface size changed the whole window");

    // More room between the lines: fewer of them, and the cursor still.
    const rowsBefore = await evaluate(`${terminal}.rows`);
    await setPreference("preference-line-height", "150");
    await setPreference("preference-cursor-blink", false);
    await until(
      "fewer, higher lines and a cursor that stays",
      async () =>
        (await evaluate(`${terminal}.rows`)) < rowsBefore &&
        (await option("cursorBlink")) === false,
    );
    await setPreference("preference-line-height", "100");
    await setPreference("preference-cursor-blink", true);
    await until(
      "the lines as they were",
      async () => (await evaluate(`${terminal}.rows`)) === rowsBefore,
    );
    step("the line height and the cursor's blinking followed Preferences");

    // The terminal's font, size and scrollback, from Preferences.
    const columnsBefore = await evaluate(`${terminal}.cols`);
    await setPreference("preference-font-family", "Consolas");
    await setPreference("preference-font-size", "18");
    await setPreference("preference-scrollback", "2000");
    await until(
      "the terminal with the chosen font",
      async () =>
        (await option("fontSize")) === 18 &&
        (await option("fontFamily")).startsWith(`"Consolas"`) &&
        (await option("scrollback")) === 2000,
    );
    await until(
      "fewer columns with a larger font",
      async () => (await evaluate(`${terminal}.cols`)) < columnsBefore,
    );
    await until("the font saved", () =>
      /font_family: Consolas[\s\S]*font_size: 18[\s\S]*scrollback: 2000/.test(
        preferencesFile(),
      ),
    );
    await closePreferencesBeside({ shortcut: true });
    step(
      "Preferences in a tab beside the terminal: theme, font, size and scrollback showed on it at once; tab shortcuts worked on the view tab",
    );

    // Shortcuts and Ctrl+scroll size the font.
    await press("=", "Equal", 187, CTRL);
    await until(
      "a larger font (Ctrl+=)",
      async () => (await option("fontSize")) === 19,
    );
    await press("-", "Minus", 189, CTRL);
    await press("-", "Minus", 189, CTRL);
    await until(
      "a smaller font (Ctrl+-)",
      async () => (await option("fontSize")) === 17,
    );
    const middle = await centreOf(`${SHOWN_SESSION} .terminal`);
    await mouse("mouseWheel", middle, {
      deltaX: 0,
      deltaY: -100,
      modifiers: CTRL,
    });
    await until(
      "a larger font (Ctrl+scroll)",
      async () => (await option("fontSize")) === 18,
    );
    await mouse("mouseWheel", middle, {
      deltaX: 0,
      deltaY: 100,
      modifiers: CTRL,
    });
    await mouse("mouseWheel", middle, {
      deltaX: 0,
      deltaY: 100,
      modifiers: CTRL,
    });
    await until(
      "a smaller font (Ctrl+scroll)",
      async () => (await option("fontSize")) === 16,
    );
    await press("0", "Digit0", 48, CTRL);
    await until(
      "the default font size (Ctrl+0)",
      async () => (await option("fontSize")) === 14,
    );
    await press("=", "Equal", 187, CTRL);
    await until(
      "the size saved",
      async () =>
        (await option("fontSize")) === 15 &&
        /font_size: 15/.test(preferencesFile()),
    );
    step("Ctrl+= / Ctrl+- / Ctrl+0 and Ctrl+scroll sized the font");

    // The scrollback keeps the chosen number of lines.
    await type("lines 3000\r");
    await until("the end of the listing", async () =>
      /line 3000\s*test-ssh\$/.test(await screen()),
    );
    const kept = await evaluate(
      `${terminal}.buffer.active.length - ${terminal}.rows`,
    );
    if (kept !== 2000) fail(`the scrollback kept ${kept} lines, not 2000`);
    step("the scrollback kept the 2000 lines chosen");

    // Searching the scrollback: Ctrl+Shift+F, then next and previous.
    await press("F", "KeyF", 70, CTRL | SHIFT);
    await until("the search bar, taking the keys", () =>
      evaluate(
        `document.activeElement?.matches("${SHOWN_SESSION} [data-terminal-search] input[name=search]") ?? false`,
      ),
    );
    await type("line 2999");
    const results = () =>
      evaluate(
        `document.querySelector("${SHOWN_SESSION} [data-search-results]").textContent`,
      );
    await until("one match", async () => (await results()) === "1 of 1");
    await evaluate(`(() => {
      const input = document.querySelector("${SHOWN_SESSION} [data-terminal-search] input[name=search]");
      input.select();
    })()`);
    // Of the lines kept (the last 2000 and a screen), "line 29" is in
    // 2900-2999 only: 100 matches.
    await type("line 29");
    await until("a hundred matches", async () =>
      /^\d+ of 100$/.test(await results()),
    );
    const current = async () =>
      Number((await results()).match(/^(\d+) of/)?.[1]);
    const first = await current();
    // The search starts at the prompt and goes up from there.
    if (first !== 100) fail(`the search started at match ${first}, not 100`);
    await press("Enter", "Enter", 13);
    await until("the match above", async () => (await current()) === 99);
    await press("Enter", "Enter", 13, SHIFT);
    await until("the match below", async () => (await current()) === 100);
    await mouseClick(evaluate, `${SHOWN_SESSION} [data-search=previous]`);
    await until(
      "the match above (button)",
      async () => (await current()) === 99,
    );
    const selected = await evaluate(`${terminal}.getSelection()`);
    if (selected !== "line 29") fail(`the match is not selected: ${selected}`);
    await screenshot("scrollback-search");
    step("the scrollback was searched, with next and previous");

    // Copying the selected match by keyboard; Escape closes the search and
    // gives the terminal the keys again.
    await press("Escape", "Escape", 27);
    await until(
      "the search closed",
      async () =>
        !(await evaluate(
          `!!document.querySelector("${SHOWN_SESSION} [data-terminal-search]")`,
        )),
    );
    // The clipboard may hold CR LF line ends where the terminal has LF.
    const same = (a, b) =>
      a.replace(/\r\n/g, "\n").trim() === b.replace(/\r\n/g, "\n").trim();
    writeClipboard("nothing yet");
    await press("C", "KeyC", 67, CTRL | SHIFT);
    await until("the selection copied (Ctrl+Shift+C)", () =>
      same(readClipboard(), "line 29"),
    );
    // Ctrl+C with a selection copies it (and does not interrupt).
    await evaluate(`${terminal}.selectAll()`);
    const all = await evaluate(`${terminal}.getSelection()`);
    await press("c", "KeyC", 67, CTRL);
    await until("the selection copied (Ctrl+C)", () =>
      same(readClipboard(), all),
    );
    if (await evaluate(`${terminal}.hasSelection()`)) {
      fail("Ctrl+C did not clear the selection it copied");
    }
    await sleep(300);
    if (/\^C/.test(await screen())) {
      fail("Ctrl+C with a selection interrupted");
    }
    step("Ctrl+Shift+C and Ctrl+C (with a selection) copied to the clipboard");

    // Select all, clear and save, from the session's menu and by key
    // (#105). The save dialog is the system's: only that the entry is
    // there is checked here (the file is the core's and the interface
    // tests').
    await evaluate(`${terminal}.clearSelection()`);
    await sessionAction(evaluate, "select-all");
    await until("everything selected (menu)", async () =>
      (await evaluate(`${terminal}.getSelection()`)).includes("line 1500"),
    );
    await evaluate(`${terminal}.clearSelection()`);
    await press("A", "KeyA", 65, CTRL | SHIFT);
    await until("everything selected (Ctrl+Shift+A)", async () =>
      (await evaluate(`${terminal}.getSelection()`)).includes("line 1500"),
    );
    await mouseClick(evaluate, `${SHOWN_SESSION} [data-session-menu]`);
    await until("the session's menu", () => menuEntries(evaluate));
    if (!(await menuEntries(evaluate)).includes("save-scrollback")) {
      fail("the session menu does not offer Save scrollback as text");
    }
    await press("Escape", "Escape", 27);
    await until(
      "the menu closed",
      async () =>
        !(await evaluate(`!!document.querySelector("[data-session-actions]")`)),
    );
    await sessionAction(evaluate, "clear-scrollback");
    await until(
      "the scrollback cleared (menu)",
      async () =>
        (await evaluate(
          `${terminal}.buffer.active.length - ${terminal}.rows`,
        )) === 0,
    );
    // Clear by key, with scrollback to clear again.
    await evaluate(
      `${terminal}.write("\\r\\n" + Array.from({ length: 80 }, (_, i) => "again " + (i + 1)).join("\\r\\n"))`,
    );
    await until(
      "scrollback to clear again",
      async () =>
        (await evaluate(
          `${terminal}.buffer.active.length - ${terminal}.rows`,
        )) > 0,
    );
    await press("K", "KeyK", 75, CTRL | SHIFT);
    await until(
      "the scrollback cleared (Ctrl+Shift+K)",
      async () =>
        (await evaluate(
          `${terminal}.buffer.active.length - ${terminal}.rows`,
        )) === 0,
    );
    step(
      "Select all, Clear scrollback and Save scrollback are in the session menu",
    );

    // The hex view (#108): the bytes the session received, as offset, hex
    // and ASCII, shown from the session's menu; display only.
    await sessionAction(evaluate, "hex-view");
    await until("the hex view", () =>
      evaluate(`!!document.querySelector("[data-hex-view] [data-hex-dump]")`),
    );
    // Only what arrives after it opened is captured.
    await type("lines 5\r");
    await until("received bytes in the hex view", async () => {
      const dump = await evaluate(
        `document.querySelector("[data-hex-dump]").textContent`,
      );
      // The hex column of every line (after the offset, before the ASCII),
      // joined: the bytes of "line " (the test server's output) are in it.
      const hex = dump
        .split("\n")
        .map((row) => row.slice(10, 58).replace(/\s+/g, ""))
        .join("");
      return /^[0-9a-f]{8} {2}/.test(dump) && hex.includes("6c696e6520");
    });
    await mouseClick(evaluate, "[data-hex-clear]");
    await until(
      "the hex view cleared",
      async () =>
        (await evaluate(
          `document.querySelector("[data-hex-dump]").textContent.trim()`,
        )) === "",
    );
    await mouseClick(evaluate, "[data-hex-close]");
    await until(
      "the hex view closed",
      async () =>
        !(await evaluate(`!!document.querySelector("[data-hex-view]")`)),
    );
    step("The hex view shows the received bytes, clears and closes");

    // `later 0 <text>` prints the text, before or after the next prompt.
    const ran = (marker) => async () =>
      new RegExp(`(^|\\n|\\$ )${marker}\\s*(\\n|$)`).test(await screen());
    // Pasting by keyboard, three ways.
    const pastes = [
      ["Ctrl+Shift+V", () => press("V", "KeyV", 86, CTRL | SHIFT)],
      ["Ctrl+V", () => press("v", "KeyV", 86, CTRL)],
      ["Shift+Insert", () => press("Insert", "Insert", 45, SHIFT)],
    ];
    for (const [name, paste] of pastes) {
      const marker = `pasted-${name.replace(/\W/g, "").toLowerCase()}`;
      writeClipboard(`later 0 ${marker}\n`);
      await paste();
      await until(`the ${name} paste run`, ran(marker));
    }
    step("Ctrl+Shift+V, Ctrl+V and Shift+Insert pasted into the session");

    // Copy-on-select is off by default. (Right-click paste too: a right
    // click then opens the browser's own menu, which is not tried here.)
    const box = await evaluate(`(() => {
      const box = document.querySelector("${SHOWN_SESSION} .xterm-screen").getBoundingClientRect();
      return { x: box.x, y: box.y, width: box.width, height: box.height };
    })()`);
    const rowHeight = box.height / (await evaluate(`${terminal}.rows`));
    const dragSelect = async () => {
      const y = box.y + rowHeight * 1.5;
      const from = { x: box.x + 2, y };
      const to = { x: box.x + box.width / 3, y };
      await mouse("mousePressed", from, { button: "left", clickCount: 1 });
      await mouse("mouseMoved", to, { button: "left", buttons: 1 });
      await mouse("mouseReleased", to, { button: "left", clickCount: 1 });
    };
    const rightClick = () =>
      mouseClick(evaluate, `${SHOWN_SESSION} .xterm-screen`, {
        button: "right",
      });
    writeClipboard("not a selection");
    await dragSelect();
    if (!(await evaluate(`${terminal}.hasSelection()`))) {
      fail("dragging selected nothing");
    }
    await sleep(800);
    if (!same(readClipboard(), "not a selection")) {
      fail(`selecting copied while copy-on-select is off: ${readClipboard()}`);
    }

    // A right-click opens the terminal's own short menu, and Escape gives the
    // keys back.
    await rightClick();
    await until("the menu of the terminal", () =>
      evaluate(
        `["copy", "paste", "select-everything", "find"].every((id) => document.querySelector("[data-session-action=" + id + "]"))`,
      ),
    );
    await press("Escape", "Escape", 27);
    await until("the menu of the terminal closed", () =>
      evaluate(
        `!document.querySelector("[data-session-action=select-everything]") && !!document.activeElement?.closest(".terminal")`,
      ),
    );

    await openPreferencesBeside();
    await setPreference("preference-copy-on-select", true);
    await setPreference("preference-right-click-paste", true);
    await until("the copy and paste options saved", () =>
      /copy_on_select: true[\s\S]*right_click_paste: true/.test(
        preferencesFile(),
      ),
    );
    await closePreferencesBeside();
    await dragSelect();
    const selection = await evaluate(`${terminal}.getSelection()`);
    if (!selection.trim()) fail("dragging selected nothing");
    await until("the selection copied on select", () =>
      same(readClipboard(), selection),
    );
    writeClipboard("later 0 pasted-right-click\n");
    await rightClick();
    await until("the right-click paste run", ran("pasted-right-click"));
    step("copy-on-select and right-click paste work once turned on");
  } finally {
    await devtools.send("Emulation.setEmulatedMedia", { features: [] });
    writeClipboard(savedClipboard);
  }
}
