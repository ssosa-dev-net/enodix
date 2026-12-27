// Areas of the end-to-end smoke test (scripts/smoke.mjs). Sessions over SSH, telnet and serial, from the quick-connect form and from the
// tree, with their logs.

import { X509Certificate, createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import {
  connect as tcpConnect,
  createServer as createTcpServer,
} from "node:net";
import { tmpdir as osTmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CLOSED_PORT,
  HOST_EDITOR,
  PASSWORD,
  PREFERENCES,
  SHOWN_SESSION,
  SSH_PORT,
  TELNET_PORT,
  TELNET_TLS_CA_PORT,
  TELNET_TLS_PORT,
  USERNAME,
  appData,
  checkHeaderLine,
  clickButton,
  closeHostEditor,
  closePreferences,
  closeTabOf,
  fail,
  hostActionOffered,
  labCaFile,
  menuEntries,
  mouseClick,
  mouseClickElement,
  openHostEditor,
  openPreferences,
  screenOf,
  sessionAction,
  showDetails,
  until,
  userData,
  workspace,
  workspaceLogs,
} from "./helpers.mjs";

// A public key the test server does not have: stored as the server's key,
// it makes the server's real key look changed.
const OTHER_KEY_FILE = "crates/core/tests/fixtures/keys/rsa_client.pub";

/** OpenSSH's SHA-256 fingerprint of a public key line. */
function fingerprint(keyLine) {
  const blob = Buffer.from(keyLine.split(/\s+/)[1], "base64");
  const digest = createHash("sha256").update(blob).digest("base64");
  return `SHA256:${digest.replace(/=+$/, "")}`;
}

/**
 * Quick connections to the test server, from the first (its host key asked
 * about) to a changed host key: typing, colours, long output, reconnecting,
 * the header and its menu, Duplicate, and what a failed connection says.
 */
export async function quickConnections({
  evaluate,
  devtools,
  text,
  screen,
  status,
  click,
  type,
  fillForm,
  quickConnect,
  hostKeyCheck,
  decideHostKey,
  mouse,
  centreOf,
  screenshot,
  step,
}) {
  // The first connection asks about the host key, showing its type and
  // fingerprint; trusting it once connects.
  await quickConnect(PASSWORD);
  const firstUse = await hostKeyCheck("first-use");
  if (!/ssh-ed25519/.test(firstUse.text) || !firstUse.presented) {
    fail(
      `the host-key question lacks the type or fingerprint: ${firstUse.text}`,
    );
  }
  await screenshot("host-key-first-use");
  await decideHostKey("trustOnce");
  // Quick-connect opens an interactive shell.
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );
  step("quick-connect opened a shell and the prompt appeared");

  // Typing reaches the shell and its output is shown.
  await type("size\r");
  const sizeBefore = await until(
    "the output of `size`",
    async () => (await screen()).match(/size\s*(\d+x\d+)/)?.[1],
  );
  step(`typing works; the remote terminal is ${sizeBefore}`);

  // Colours are rendered: "down" arrives bold, "up" in 256-colour green (46).
  await type("colors\r");
  await until("coloured output", () =>
    evaluate(`(() => {
      // From the buffer: the WebGL renderer draws no text into the page.
      const buffer = document.querySelector("${SHOWN_SESSION} .terminal").xterm.buffer.active;
      const cells = [];
      for (let y = 0; y < buffer.length; y++) {
        const line = buffer.getLine(y);
        let word = "";
        let first = null;
        for (let x = 0; x <= line.length; x++) {
          const cell = x < line.length ? line.getCell(x) : null;
          const char = cell?.getChars() ?? "";
          if (char && char !== " ") {
            word += char;
            first ??= cell;
          } else if (word) {
            cells.push({ word, cell: first });
            word = "";
            first = null;
          }
        }
      }
      const has = (text, test) => cells.some(({ word, cell }) => word === text && test(cell));
      return has("down", (cell) => cell.isBold()) &&
        has("up", (cell) => cell.isFgPalette() && cell.getFgColor() === 46);
    })()`),
  );
  await screenshot("session");
  step("colours are rendered");

  // A full-screen program's output leaves the main screen intact.
  await type("fullscreen\r");
  await until("the prompt after a full-screen program", async () =>
    /fullscreen\s*test-ssh\$/.test(await screen()),
  );
  step("full-screen program output is handled");

  await zmodemOffers({ type, evaluate, screen, screenshot, step });

  await inputOrigins({ type, evaluate, mouse, centreOf, devtools, step });

  // Resizing the window resizes the remote terminal.
  const { windowId, bounds } = await devtools.send(
    "Browser.getWindowForTarget",
  );
  await devtools.send("Browser.setWindowBounds", {
    windowId,
    // 800 px wide whatever the window started at: later steps ("at 800 px")
    // rely on it, and a CI runner's screen starts it narrower (1028 px).
    bounds: { width: 800, height: bounds.height - 200 },
  });
  await type("size\r");
  const sizeAfter = await until("a new size from `size`", async () => {
    const sizes = [...(await screen()).matchAll(/size\s*(\d+x\d+)/g)];
    const latest = sizes.at(-1)?.[1];
    return latest && latest !== sizeBefore ? latest : null;
  });
  step(`resizing the window resized the remote terminal to ${sizeAfter}`);

  // Output larger than one message arrives complete and in order.
  await type("lines 3000\r");
  await until("the end of a long listing", async () =>
    /line 2999\s*line 3000\s*test-ssh\$/.test(await screen()),
  );
  step("a long listing arrives complete");

  // Output far beyond the core's flow-control window keeps flowing, so the
  // interface acknowledges what the terminal consumes.
  await type("lines 200000\r");
  await until("the end of a 2.5 MB listing", async () =>
    /line 199999\s*line 200000\s*test-ssh\$/.test(await screen()),
  );
  step("a 2.5 MB listing arrives complete");

  // A flood of output can be stopped with Ctrl+C.
  await type("flood\r");
  await until("the flood", async () => (await screen()).includes("flood"));
  await sleep(1000);
  const ctrlC = {
    key: "c",
    code: "KeyC",
    windowsVirtualKeyCode: 67,
    modifiers: 2,
  };
  await devtools.send("Input.dispatchKeyEvent", { type: "keyDown", ...ctrlC });
  await devtools.send("Input.dispatchKeyEvent", { type: "keyUp", ...ctrlC });
  await until("the prompt after Ctrl+C", async () =>
    /\^C\s*test-ssh\$\s*$/.test(await screen()),
  );
  step("Ctrl+C stops a flood of output and the prompt returns");

  // The remote end exiting is reflected in the interface.
  await type("exit\r");
  await until("the closed status", async () =>
    (await status()).startsWith("Closed: the remote end closed the session"),
  );
  step(`remote exit is shown: "${await status()}"`);

  // Closing the session from the interface is reflected too. A key trusted
  // once is asked about again; this time it is remembered, in the app's
  // data folder.
  await click("New connection");
  await quickConnect(PASSWORD);
  const again = await hostKeyCheck("first-use");
  if (again.presented !== firstUse.presented) {
    fail(
      `the fingerprint changed: ${again.presented} vs ${firstUse.presented}`,
    );
  }
  await decideHostKey("trustAndRemember");
  const knownHosts = join(appData, "known_hosts");
  await until("the remembered host key", () =>
    readFileSync(knownHosts, "utf8").startsWith(
      `[127.0.0.1]:${SSH_PORT} ssh-ed25519 `,
    ),
  );
  step("the first connection asked about the host key; it was remembered");
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );

  // A dropped connection keeps the terminal and its scrollback, says why,
  // and Enter reconnects it in place.
  await type("lines 3\r");
  await until("output before the drop", async () =>
    /line 3\s*test-ssh\$/.test(await screen()),
  );
  await type("drop\r");
  await until(
    "the lost connection",
    async () => (await status()) === "Closed: connection lost",
  );
  await until("the reconnect hint", async () =>
    (await text(`${SHOWN_SESSION} [data-session-ended]`)).includes(
      "Press Enter to reconnect",
    ),
  );
  if (
    !(await evaluate(
      `!!document.querySelector("${SHOWN_SESSION} [data-session-reconnect]")`,
    ))
  ) {
    fail("a closed session has no Reconnect button");
  }
  if (!(await screen()).includes("line 3")) {
    fail("the scrollback is gone after the connection dropped");
  }
  await screenshot("connection-lost");
  await type("\r");
  await until(
    "the reconnected session",
    async () => (await status()) === "Connected",
  );
  await until("a new prompt after the reconnect marker", async () =>
    /reconnecting ---\s*test-ssh\$/.test(await screen()),
  );
  if (!(await screen()).includes("line 3")) {
    fail("the scrollback is gone after reconnecting");
  }
  step("a dropped session said why and reconnected in place with Enter");

  // The session's header is one quiet line; its actions are in a menu
  // there and on the tab's context menu (#67).
  await checkHeaderLine(evaluate, SHOWN_SESSION, [
    "[data-session-protocol=ssh]",
    "[data-session-menu]",
  ]);
  // One click each for what is used most (#705); in a pane as narrow as this
  // one the snippets are in the menu. A quick session has no host whose files
  // could be shown.
  const headerButtons = await evaluate(
    `[...document.querySelectorAll(${JSON.stringify(`${SHOWN_SESSION} .session header button`)})].map((button) => Object.keys(button.dataset)[0])`,
  );
  if (
    JSON.stringify(headerButtons) !==
    JSON.stringify(["headerSearch", "sessionMenu"])
  ) {
    fail(`the session header's buttons are ${JSON.stringify(headerButtons)}`);
  }
  await mouseClick(evaluate, `${SHOWN_SESSION} [data-session-menu]`);
  await until("the header's menu", () => menuEntries(evaluate));
  const headerEntries = await menuEntries(evaluate);
  if (
    JSON.stringify(headerEntries) !==
    JSON.stringify([
      // The header's button that has no room in a pane as narrow as this.
      "snippets",
      "select-all",
      "clear-scrollback",
      "save-scrollback",
      "hex-view",
      "multi-send",
      // Files to and from the device (#135, #136).
      "send-file",
      "receive-file",
      // Record the typed lines as a snippet's steps (#162).
      "record",
      // A quick session can be saved as a host (#132).
      "save-as-host",
      "duplicate",
      "open-in-window",
      "disconnect",
    ])
  ) {
    fail(`the header's menu offers ${JSON.stringify(headerEntries)}`);
  }
  // Under their groups' names (#705).
  const groups = await evaluate(
    `[...document.querySelectorAll("[data-session-actions] [role=separator]")].map((line) => line.getAttribute("aria-label"))`,
  );
  if (JSON.stringify(groups) !== '["Terminal","Send","Session"]')
    fail(`the header's menu has the groups ${JSON.stringify(groups)}`);
  for (const type of ["keyDown", "keyUp"]) {
    await devtools.send("Input.dispatchKeyEvent", {
      type,
      key: "Escape",
      code: "Escape",
      windowsVirtualKeyCode: 27,
    });
  }
  await until(
    "the header's menu closed",
    async () => (await menuEntries(evaluate)).length === 0,
  );
  // The status line: the vault and the active terminal's size.
  const sizesBefore = [...(await screen()).matchAll(/size\s*\d+x\d+/g)].length;
  await type("size\r");
  const reported = await until("the terminal's size", async () => {
    const all = [...(await screen()).matchAll(/size\s*(\d+)x(\d+)/g)];
    return all.length > sizesBefore ? all.at(-1) : null;
  });
  const statusLine = await evaluate(`(() => {
    const size = document.querySelector("[data-status-line] [data-status-size]");
    return {
      vault: document.querySelector("[data-status-line] [data-status-vault]")?.dataset.statusVault,
      cols: size?.dataset.cols,
      rows: size?.dataset.rows,
    };
  })()`);
  if (
    statusLine.vault !== "off" ||
    statusLine.cols !== reported[1] ||
    statusLine.rows !== reported[2]
  ) {
    fail(
      `the status line shows ${JSON.stringify(statusLine)}, the terminal is ${reported[1]}x${reported[2]}`,
    );
  }
  step(
    `the session header is one line with its actions in a menu; the status line shows the vault (off) and ${reported[1]}x${reported[2]}`,
  );

  // Duplicate opens a second session to the same host in a tab beside the
  // first.
  const switchTo = (index) =>
    mouseClickElement(
      evaluate,
      `document.querySelectorAll("[role=tab]")[${index}]`,
      `tab ${index}`,
    );
  // From the tab's context menu: the header's actions, Rename tab (#106), then Close tab.
  await mouseClick(evaluate, "[role=tab][aria-selected=true]", {
    button: "right",
  });
  await until("the tab's context menu", () => menuEntries(evaluate));
  const tabEntries = await menuEntries(evaluate);
  if (
    JSON.stringify(tabEntries) !==
    JSON.stringify([...headerEntries, "rename-tab", "close-tab"])
  ) {
    fail(`the tab's context menu offers ${JSON.stringify(tabEntries)}`);
  }
  await mouseClick(
    evaluate,
    `[data-session-actions] [data-session-action=duplicate]`,
  );
  await until("two sessions", () =>
    evaluate(`document.querySelectorAll(".slot[data-tab]").length === 2`),
  );
  await until(
    "the duplicate connected",
    async () => (await status()) === "Connected",
  );
  await until("the duplicate's prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );
  if ((await screen()).includes("line 3")) {
    fail("the duplicate shows the first session's output");
  }
  await type("size\r");
  await until("the duplicate's own output", async () =>
    /size\s*\d+x\d+/.test(await screen()),
  );
  await screenshot("duplicate");
  await switchTo(0);
  await until("the first session again", async () =>
    (await screen()).includes("line 3"),
  );
  if ((await status()) !== "Connected") {
    fail(`the first session is not connected: ${await status()}`);
  }
  // Closing the duplicate leaves the first session running.
  await switchTo(1);
  await until(
    "the duplicate again",
    async () => !(await screen()).includes("line 3"),
  );
  // The first session's buttons are there too, out of sight.
  const clickShown = (label) => clickButton(evaluate, label, SHOWN_SESSION);
  await sessionAction(evaluate, "disconnect");
  await until("the duplicate closed", async () =>
    (await status()).startsWith("Closed"),
  );
  await clickShown("New connection");
  await until("one session left", () =>
    evaluate(`document.querySelectorAll(".slot[data-tab]").length === 1`),
  );
  await switchTo(0);
  await until(
    "the first session still connected",
    async () => (await status()) === "Connected",
  );
  step("Duplicate opened a second session to the same host, each on its own");

  await sessionAction(evaluate, "disconnect");
  await until(
    "the closed status",
    async () => (await status()) === "Closed: session closed",
  );
  step("disconnecting is shown");

  // A wrong password is reported.
  await click("New connection");
  await quickConnect("wrong");
  await until(
    "the authentication failure",
    async () => (await status()) === "Closed: authentication failed",
  );
  // It says what to check (#116), and Enter reconnects (a quick connection
  // as it was made; a host's with what it has then: `credentialProfiles`
  // corrects a profile's password and reconnects, #130).
  const failedBar = `${SHOWN_SESSION} [data-session-ended]`;
  await until("the authentication failure's advice", async () =>
    (await text(`${failedBar} [data-session-advice]`)).includes(
      "Check the username and password",
    ),
  );
  const failedWords = await text(failedBar);
  if (
    !failedWords.includes("Press Enter to reconnect.") ||
    failedWords.includes("same settings")
  ) {
    fail(`the failure's bar says: ${failedWords}`);
  }
  await screenshot("authentication-failed");
  step(
    "a wrong password is reported with what to check (the remembered key was not asked about)",
  );

  // A port nobody listens on is reported as refused.
  await click("New connection");
  await until("the quick-connect form", () =>
    evaluate(`!!document.querySelector("input[name=host]")`),
  );
  await fillForm({
    host: "127.0.0.1",
    port: String(CLOSED_PORT),
    username: USERNAME,
    password: PASSWORD,
  });
  await until(
    "the refused connection",
    async () =>
      (await status()) ===
      `Closed: 127.0.0.1 refused the connection on port ${CLOSED_PORT}`,
  );
  await until("the refused connection's advice", async () =>
    (
      await text(`${SHOWN_SESSION} [data-session-ended] [data-session-advice]`)
    ).includes("Nothing accepts connections on port 1: check the Port setting"),
  );
  step(
    `a refused connection is reported, with what to check: "${await status()}"`,
  );

  // A changed key blocks the connection, shows both fingerprints, and goes
  // on only when the user replaces the stored key.
  const realKeyLine = readFileSync(knownHosts, "utf8");
  const otherKey = readFileSync(OTHER_KEY_FILE, "utf8").trim();
  writeFileSync(knownHosts, `[127.0.0.1]:${SSH_PORT} ${otherKey}\n`);
  await click("New connection");
  await quickConnect(PASSWORD);
  const changed = await hostKeyCheck("changed");
  if (
    changed.stored !== fingerprint(otherKey) ||
    changed.presented !== firstUse.presented
  ) {
    fail(`the changed-key warning shows ${JSON.stringify(changed)}`);
  }
  await screenshot("host-key-changed");
  await decideHostKey("cancel");
  await until("the refused connection", async () =>
    (await status()).includes("host key has changed"),
  );
  if (!readFileSync(knownHosts, "utf8").includes(otherKey.split(" ")[1])) {
    fail("cancelling changed the stored key");
  }
  await click("New connection");
  await quickConnect(PASSWORD);
  await hostKeyCheck("changed");
  await decideHostKey("trustAndRemember");
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  if (readFileSync(knownHosts, "utf8") !== realKeyLine) {
    fail("replacing the key did not store the server's key alone");
  }
  await sessionAction(evaluate, "disconnect");
  await until("the closed status", async () =>
    (await status()).startsWith("Closed"),
  );
  step("a changed host key was blocked, then replaced on request");
}

/**
 * A host of the tree opened by a double-click, its session log, where logs go
 * and what they are called, and its role in the tree and the header.
 */
export async function hostSession({
  evaluate,
  text,
  type,
  fillForm,
  doubleClick,
  status,
  screen,
  screenshot,
  step,
}) {
  // Double-clicking a host in the tree prompts for credentials and opens an
  // SSH session to its management address, on the port its folder sets.
  await mouseClickElement(
    evaluate,
    `[...document.querySelectorAll("nav button[aria-expanded]")].find((b) => b.textContent.includes("Lab"))`,
    "the Lab folder",
  );
  const hostButton = '[data-host="Lab/smoke-r1.yaml"]';
  await until("the host in the tree", () =>
    evaluate(`!!document.querySelector(${JSON.stringify(hostButton)})`),
  );
  await doubleClick(hostButton);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("smoke-r1"),
  );
  await until("the inherited port in the prompt", async () =>
    (await text("main p")).includes(`127.0.0.1:${SSH_PORT}`),
  );
  await fillForm({ username: USERNAME, password: PASSWORD });
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );
  await screenshot("host-session");
  step("double-clicking a host opened a session to it on its folder's port");

  // Sessions are logged as plain text under the data folder's logs (the
  // app's per-user log folder when ENODIX_DATA_DIR is not set): by
  // workspace, tree path and host, and quick connections by address.
  await type("colors\r");
  await until("coloured output in the host session", async () =>
    (await screen()).includes("down up"),
  );
  const logFolder = join(appData, "logs");
  // Kept apart by the workspace's id (#151): `<folder name>-<short id>`.
  const hostLogs = join(
    workspaceLogs(logFolder, "smoke-workspace"),
    "Lab",
    "smoke-r1",
  );
  const hostLog = await until("the host session's log file", () => {
    if (!existsSync(hostLogs)) return null;
    const files = readdirSync(hostLogs);
    return files.length === 1 &&
      /^\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d\.log$/.test(files[0])
      ? join(hostLogs, files[0])
      : null;
  });
  await until("the command and its output in the log", () =>
    readFileSync(hostLog, "utf8").includes("test-ssh$ colors\ndown up\n"),
  );
  if (readFileSync(hostLog, "utf8").includes("\x1b")) {
    fail("the session log holds terminal control sequences");
  }
  const quickLogs = readdirSync(join(logFolder, "quick connect", "127.0.0.1"));
  if (quickLogs.length < 3) {
    fail(`expected a log per quick connection, found ${quickLogs.join(", ")}`);
  }
  await showDetails(evaluate);
  await openHostEditor(evaluate);
  if (
    !(await text(`${HOST_EDITOR} [data-setting-note=logging]`)).includes(
      "secrets",
    )
  ) {
    fail("the logging setting does not warn that logs can contain secrets");
  }
  // The Backspace and Delete settings are among the connection settings, and
  // so are the line options of telnet and raw TCP (#133), with the raw
  // protocol among the protocols to choose, and the proxy and its login
  // (#127).
  for (const key of [
    "backspace",
    "delete_key",
    "enter_sends",
    "local_echo",
    "telnet_tls",
    "tls_ca_file",
    "log_actions",
    "proxy",
    "proxy_login",
    "proxy_command",
  ]) {
    if (
      !(await evaluate(
        `!!document.querySelector(${JSON.stringify(`${HOST_EDITOR} [data-setting=${key}]`)})`,
      ))
    ) {
      fail(`the host editor has no ${key} setting`);
    }
  }
  if (
    !(await evaluate(
      `!!document.querySelector(${JSON.stringify(`${HOST_EDITOR} [data-setting=protocol] option[value=raw]`)})`,
    ))
  ) {
    fail("the host editor's protocol setting does not offer raw TCP");
  }
  await closeHostEditor(evaluate);
  if (!(await hostActionOffered(evaluate, "session-logs"))) {
    fail("the side panel has no action to open the host's log folder");
  }
  step("sessions were logged as plain text by workspace, path, host and time");

  // Where logs go and what the files are called (#151): per computer, in
  // Preferences. A template the core refuses says why and is not saved; a
  // ticket in the name is asked over the pane as the session opens.
  const preferencesFile = join(appData, "preferences.yaml");
  const setPreference = (name, value) =>
    evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(`${PREFERENCES} [name=${name}]`)});
      field.value = ${JSON.stringify(value)};
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  const slashes = (path) => path.replace(/[\\/]+/g, "/").toLowerCase();
  await openPreferences(evaluate);
  await until("the session log section", () =>
    evaluate(
      `!!document.querySelector("${PREFERENCES} [data-log-folder-now]")`,
    ),
  );
  if (
    !slashes(await text(`${PREFERENCES} [data-log-folder-now]`)).includes(
      slashes(logFolder),
    )
  ) {
    fail(
      `the preferences say logs go to: ${await text(`${PREFERENCES} [data-log-folder-now]`)}`,
    );
  }
  // The logs so far, against the record of hashes beside them (#154).
  await mouseClick(evaluate, `${PREFERENCES} [data-log-check-run]`);
  await until(
    "the check of the logs",
    () =>
      evaluate(`!!document.querySelector("${PREFERENCES} [data-log-check]")`),
    60_000,
  );
  if (
    !(await evaluate(
      `!!document.querySelector("${PREFERENCES} [data-log-check=passed]")`,
    ))
  ) {
    fail(
      `the logs do not match their record: ${await text(`${PREFERENCES} [data-log-check]`)}`,
    );
  }
  // Copies of the logs (#154): a folder, and a syslog server of this script.
  // A folder that is no full path is refused beside the field.
  const logCopies = join(userData, "log-copies");
  mkdirSync(logCopies);
  let syslogGot = "";
  const syslogServer = createTcpServer((socket) => {
    socket.on("error", () => {});
    socket.on("data", (chunk) => (syslogGot += chunk.toString("utf8")));
  });
  await new Promise((resolve) => syslogServer.listen(0, "127.0.0.1", resolve));
  const copyField = `document.querySelector("${PREFERENCES} [name=preference-log-copy-folder]").value`;
  await setPreference("preference-log-copy-folder", "log-copies");
  await until("the refused folder for copies", async () =>
    (await text(`${PREFERENCES} [data-log-copy-refused]`)).includes(
      "not a full path",
    ),
  );
  if ((await evaluate(copyField)) !== "") {
    fail("a refused folder for copies of the logs stayed in the field");
  }
  await setPreference("preference-log-copy-folder", logCopies);
  await setPreference(
    "preference-log-syslog",
    `tcp://127.0.0.1:${syslogServer.address().port}`,
  );
  await until("the warning that TCP is not encrypted", async () =>
    (await text(`${PREFERENCES} [data-log-copy-warning=syslog]`)).includes(
      "not encrypted",
    ),
  );
  await screenshot("log-copies");
  await setPreference("preference-log-file-name", "{nothing}");
  await until("the refused template's reason", async () =>
    (await text(`${PREFERENCES} [data-log-name-error]`)).includes("{nothing}"),
  );
  if (readFileSync(preferencesFile, "utf8").includes("{nothing}")) {
    fail("a file name template the core refuses was saved");
  }
  await setPreference("preference-log-file-name", "{ticket}_{host}");
  await until("the file name template saved", () =>
    readFileSync(preferencesFile, "utf8").includes("{ticket}_{host}"),
  );
  await closePreferences(evaluate);

  await doubleClick(hostButton);
  await until("the credentials prompt", async () =>
    (await text("main h2")).includes("smoke-r1"),
  );
  await fillForm({ username: USERNAME, password: PASSWORD });
  await until("the ticket question over the pane", () =>
    evaluate(`!!document.querySelector("${SHOWN_SESSION} [data-log-ticket]")`),
  );
  if (existsSync(join(hostLogs, "CHG77_smoke-r1.log"))) {
    fail("the log file was made before the ticket was answered");
  }
  await screenshot("log-ticket");
  await fillForm({ "log-ticket": "CHG77" }, "[data-log-ticket] form");
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the log file named with the ticket and the host", () =>
    existsSync(join(hostLogs, "CHG77_smoke-r1.log")),
  );
  await sessionAction(evaluate, "disconnect");
  await until("the closed status", async () =>
    (await status()).startsWith("Closed"),
  );
  await closeTabOf(evaluate, SHOWN_SESSION);
  // The log is in the copy, and its lines and the record's reached syslog.
  await until(
    "the copy of the log",
    () =>
      readdirSync(logCopies, { recursive: true }).some((file) =>
        file.endsWith("CHG77_smoke-r1.log"),
      ),
    60_000,
  );
  await until(
    "the log's lines at the syslog server",
    () =>
      / LOG - \S.*CHG77_smoke-r1\.log: /.test(syslogGot) &&
      / RECORD - \S+ [0-9a-f]{64} \{.*"finished".*CHG77_smoke-r1/.test(
        syslogGot,
      ),
    60_000,
  );
  await openPreferences(evaluate);
  if (
    await evaluate(
      `!!document.querySelector("${PREFERENCES} [data-log-copy-problem]")`,
    )
  ) {
    fail(
      `copying the logs has a problem: ${await text(`${PREFERENCES} [data-log-copy-problem]`)}`,
    );
  }
  await setPreference("preference-log-copy-folder", "");
  await setPreference("preference-log-syslog", "");
  await until(
    "the copies turned off",
    () => !/log-copies|tcp:/.test(readFileSync(preferencesFile, "utf8")),
  );
  syslogServer.close();
  await setPreference("preference-log-file-name", "");
  await until(
    "the file name template back to the default",
    () => !readFileSync(preferencesFile, "utf8").includes("{ticket}_{host}"),
  );
  await closePreferences(evaluate);
  step(
    "the log file name template was set in the preferences, a bad one refused, the ticket was asked over the pane before the session opened, and the log was copied to a folder and a syslog server",
  );

  // Each host shows its role's icon and colour in the tree, and so does its
  // session's header; a role the workspace does not define shows neutrally.
  const roleIcon = (selector) =>
    evaluate(`(() => {
      const icon = document.querySelector(${JSON.stringify(selector + " [data-role-icon]")});
      return icon && [icon.dataset.roleIcon, getComputedStyle(icon).color];
    })()`);
  const orange = "rgb(255, 136, 0)";
  const expectIcon = async (where, selector, icon, colour) => {
    const shown = await roleIcon(selector);
    if (shown?.[0] !== icon || (colour && shown[1] !== colour)) {
      fail(`${where}: expected the ${icon} icon, got ${JSON.stringify(shown)}`);
    }
  };
  await expectIcon("tree", hostButton, "router", orange);
  await expectIcon(
    "session header",
    `${SHOWN_SESSION} .session header`,
    "router",
    orange,
  );
  if (
    (await evaluate(
      `document.querySelector(${JSON.stringify(`${SHOWN_SESSION} [data-session-role]`)})?.title`,
    )) !== "Lab router"
  ) {
    fail("the session header does not name the host's role");
  }
  await expectIcon("undefined role", '[data-host="odd.yaml"]', "unknown");
  step("roles showed their icon and colour in the tree and the session header");
}

// Input is told apart by where it came from (#34): typed and pasted text
// are the user's own; the terminal's answers to a device's queries and
// mouse reports are not (multi-send must not share them).
export async function inputOrigins({
  type,
  evaluate,
  mouse,
  centreOf,
  devtools,
  step,
}) {
  const terminal = `document.querySelector("${SHOWN_SESSION} .terminal")`;
  const recent = () => evaluate(`${terminal}.input.recent()`);
  await evaluate(`${terminal}.input.record()`);
  const ctrlC = async () => {
    const key = { key: "c", code: "KeyC", windowsVirtualKeyCode: 67 };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      modifiers: 2,
      ...key,
    });
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyUp",
      modifiers: 2,
      ...key,
    });
  };
  const found = (origin, pattern) => async () =>
    (await recent()).some(
      (input) => input.origin === origin && pattern.test(input.data),
    );

  // The device asks for the cursor position and the device attributes; the
  // terminal answers by itself.
  await type("query\r");
  await until(
    "the cursor-position report, as a reply",
    found("reply", /^\x1b\[\d+;\d+R$/),
  );
  await until(
    "the device-attributes answer, as a reply",
    found("reply", /^\x1b\[\?[\d;]*c$/),
  );
  await until("the typed command, as typed", found("typed", /^q$/));
  await until("Enter, as typed", found("typed", /^\r$/));
  // The shell echoed the answers onto its command line: that is what
  // sharing them would do to other sessions.
  await ctrlC();
  await until("Ctrl+C, as typed", found("typed", /^\x03$/));
  step("the terminal's answers to device queries are told from typed input");

  // Ctrl+6 and Ctrl+Shift+6 (Cisco's escape) both send 0x1E, as typed (#99).
  const ctrlSix = async (modifiers, key) => {
    const press = { key, code: "Digit6", windowsVirtualKeyCode: 54 };
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      modifiers,
      ...press,
    });
    await devtools.send("Input.dispatchKeyEvent", {
      type: "keyUp",
      modifiers,
      ...press,
    });
  };
  const escapes = async () =>
    (await recent()).filter(
      (input) => input.origin === "typed" && input.data === "\x1e",
    ).length;
  await ctrlSix(2, "6");
  await until(
    "Ctrl+6 sent 0x1E, as typed",
    async () => (await escapes()) === 1,
  );
  await ctrlSix(2 | 8, "^");
  await until(
    "Ctrl+Shift+6 sent 0x1E, as typed",
    async () => (await escapes()) === 2,
  );
  step("Ctrl+6 and Ctrl+Shift+6 each send 0x1E as typed input");

  await evaluate(`(() => {
    const data = new DataTransfer();
    data.setData("text/plain", "pasted-34");
    ${terminal}.querySelector("textarea").dispatchEvent(
      new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }),
    );
  })()`);
  await until("the paste, as pasted", found("pasted", /pasted-34/));
  // Recorded as it starts: Ctrl+C before it is sent would stop the paste,
  // and the keys typed meanwhile would be dropped.
  const screen = () => screenOf(evaluate, SHOWN_SESSION);
  await until("the paste echoed", async () =>
    (await screen()).includes("pasted-34"),
  );
  await ctrlC();
  await until("the prompt after Ctrl+C", async () =>
    /pasted-34\^C\s*test-ssh\$\s*$/.test(await screen()),
  );
  step("pasted text counts as the user's input");

  await type("mouse on\r");
  await until("mouse reporting on", () =>
    evaluate(`${terminal}.xterm.modes.mouseTrackingMode === "vt200"`),
  );
  await mouseClick(evaluate, `${SHOWN_SESSION} .terminal`);
  await until(
    "the mouse reports, as mouse",
    found("mouse", /^\x1b\[<0;\d+;\d+[Mm]$/),
  );
  await ctrlC();
  await type("mouse off\r");
  await until("mouse reporting off", () =>
    evaluate(`${terminal}.xterm.modes.mouseTrackingMode === "none"`),
  );
  const misplaced = (await recent()).filter(
    ({ origin, data }) =>
      (origin === "typed" || origin === "pasted") && data.includes("\x1b"),
  );
  if (misplaced.length > 0) {
    fail(
      `terminal-generated input counted as the user's: ${JSON.stringify(misplaced)}`,
    );
  }
  step("mouse reports are not counted as the user's input");
}

/** A host whose protocol is telnet opens a telnet session on double-click,
 * logging in in the terminal, marked unencrypted; the side panel offers
 * telnet for an SSH host, and SSH for a telnet one. */
export async function telnet({
  evaluate,
  text,
  click,
  type,
  doubleClick,
  status,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const hostRow = 'nav [data-host="Lab/console-sw.yaml"]';
  const hostFile = join(workspace, "Lab", "console-sw.yaml");
  const marker = `${SHOWN_SESSION} [data-unencrypted]`;
  const sidePanelButton = (way) => `.side [data-connect=${way}]`;
  const hasButton = (label) =>
    evaluate(
      `[...document.querySelectorAll("button")].some((b) => b.textContent.trim() === ${JSON.stringify(label)} && b.checkVisibility())`,
    );
  const newConnection = async () => {
    await until("the New connection button", () => hasButton("New connection"));
    await click("New connection");
  };
  const loginPrompt = async () => {
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the device's login prompt", async () =>
      (await screen()).includes("Username:"),
    );
  };

  await sessionAction(evaluate, "disconnect", SHOWN_SESSION, 0).catch(() => {});
  await click("New connection").catch(() => {});
  // Local echo on (#357): the header says so, and the password typed at
  // the device's password question is not echoed.
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\nlocal_echo: on\n`,
  );
  await until("the telnet host in the tree", () => exists(hostRow));
  await doubleClick(hostRow);
  await loginPrompt();
  await until("the local echo marker", () =>
    exists(`${SHOWN_SESSION} [data-local-echo]`),
  );
  await type(`${USERNAME}\r`);
  await until("the password prompt", async () =>
    (await screen()).includes("Password:"),
  );
  await type(`${PASSWORD}\r`);
  await until("the telnet device's prompt", async () =>
    (await screen()).includes("test-telnet>"),
  );
  if ((await screen()).includes(PASSWORD)) {
    fail("local echo showed the password typed at the password question");
  }
  step(
    "local echo on says so in the header and does not echo a password typed at the device's password question",
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\n`,
  );
  // The live reload takes the file in with one written after it, whose row
  // says that it has.
  const after = join(workspace, "Lab", "written-after.yaml");
  const afterRow = 'nav [data-host="Lab/written-after.yaml"]';
  writeFileSync(after, "address: 192.0.2.99\n");
  await until("the telnet host read again", () => exists(afterRow));
  rmSync(after);
  await until(
    "only the telnet host left",
    async () => !(await exists(afterRow)) && (await exists(hostRow)),
  );

  // Double-click: no credentials prompt; the device asks in the terminal.
  await doubleClick(hostRow);
  await loginPrompt();
  if (await exists("main input[name=password]")) {
    fail("a telnet host asked for credentials before connecting");
  }
  if ((await text(marker)).trim() !== "Unencrypted") {
    fail(
      `the telnet session is not marked unencrypted: "${await text(marker)}"`,
    );
  }
  await type(`${USERNAME}\r`);
  await until("the password prompt", async () =>
    (await screen()).includes("Password:"),
  );
  await type(`${PASSWORD}\r`);
  await until("the telnet device's prompt", async () =>
    (await screen()).includes("test-telnet>"),
  );
  if ((await screen()).includes(PASSWORD)) fail("the password was shown");
  await type("size\r");
  const size = await until(
    "the output of `size`",
    async () => (await screen()).match(/size\s*(\d+x\d+)/)?.[1],
  );
  if (size.startsWith("0x") || size.endsWith("x0")) {
    fail(`the telnet device was not told the window size: ${size}`);
  }
  await checkHeaderLine(evaluate, SHOWN_SESSION, [
    "[data-unencrypted]",
    "[data-session-protocol=telnet]",
  ]);
  await screenshot("telnet-session");
  step(
    `double-clicking a telnet host logged in in the terminal (${size}), marked unencrypted`,
  );

  // Behind a console server a telnet session transfers files as a serial
  // one does (#136). Choosing the file opens a native dialog, which the
  // smoke test cannot drive: the core's tests cover the transfers.
  await sessionAction(evaluate, "send-file");
  const protocolChoice = "[data-modem-form=send] [data-modem-protocol]";
  await until("the file transfer form", () => exists(protocolChoice));
  const transfers = await evaluate(`(() => {
    const choice = document.querySelector(${JSON.stringify(protocolChoice)});
    return [choice.value, ...[...choice.options].map((o) => o.value)].join(" ");
  })()`);
  if (transfers !== "xmodem1k xmodem1k xmodemCrc xmodem ymodem zmodem") {
    fail(`a telnet session's transfer form offers "${transfers}"`);
  }
  await screenshot("telnet-transfer-form");
  await mouseClick(evaluate, "[data-modem-form] [data-modem=cancel]");
  await until(
    "the file transfer form gone",
    async () => !(await exists("[data-modem-form]")),
  );
  step("a telnet session's Send file… offers XMODEM, YMODEM and ZMODEM");
  // Receiving, the form says how much a device may write.
  await sessionAction(evaluate, "receive-file");
  const receiveLimits = "[data-modem-form=receive] [data-modem-limits]";
  await until("the receive form's limits", () => exists(receiveLimits));
  const limitsText = await text(receiveLimits);
  if (!limitsText.includes("1.0 GiB, then stops")) {
    fail(`the XMODEM receive form says "${limitsText}" of its limits`);
  }
  await mouseClick(evaluate, "[data-modem-form] [data-modem=cancel]");
  await until(
    "the receive form gone",
    async () => !(await exists("[data-modem-form]")),
  );
  step("a telnet session's Receive file… says how much it takes");

  // The session's header opens its host's details, bringing back the
  // Hosts view if another one is shown.
  await mouseClick(evaluate, `[data-rail=snippets]`);
  await until("the snippets view", () => exists("[data-side-view=snippets]"));
  await sessionAction(evaluate, "details");
  await until("the telnet host's details from its session", async () =>
    (
      await text("[data-side-view=hosts] [data-details-sheet=host] h2")
    ).includes("console-sw"),
  );
  step("a session's Details opened its host's sheet over the Hosts view");

  // The side panel offers SSH for the telnet host, and telnet for an SSH one.
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the SSH button for the telnet host", () =>
    exists(sidePanelButton("ssh")),
  );
  if (await exists(sidePanelButton("telnet"))) {
    fail("the side panel offers telnet for a host whose protocol is telnet");
  }
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\n`,
  );
  await until("the Telnet button for an SSH host", () =>
    exists(sidePanelButton("telnet")),
  );
  await mouseClick(evaluate, sidePanelButton("telnet"));
  await loginPrompt();
  if (!(await exists(marker))) fail("the telnet session is not marked");
  step(
    "the side panel opened a telnet session to a host whose protocol is SSH",
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  // A raw TCP session (#133), end to end against the telnet device's port:
  // the bytes come as they are (its negotiation too, never answered), what
  // is typed goes out as typed (Enter is a CR, which the terminal sends and
  // the host's `enter_sends` makes CR LF), the device answers it.
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: raw\nenter_sends: crlf\n`,
  );
  // The raw host offers SSH as another way (an SSH host does not).
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the SSH button for the raw host", () =>
    exists(sidePanelButton("ssh")),
  );
  await doubleClick(hostRow);
  await loginPrompt();
  if (!(await exists(`${SHOWN_SESSION} [data-session-protocol=raw]`))) {
    fail("the raw session's header does not say raw");
  }
  if ((await text(marker)).trim() !== "Unencrypted") {
    fail(`the raw session is not marked unencrypted: "${await text(marker)}"`);
  }
  await type(`${USERNAME}\r`);
  await until("the raw device's password prompt", async () =>
    (await screen()).includes("Password:"),
  );
  step(
    "a raw TCP session carried the device's bytes and what was typed, marked unencrypted",
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  // Telnet over TLS (#133), against the test device's self-signed
  // certificate: the card shows it as a certificate with its SHA-256
  // fingerprint; trusted and remembered, the session connects, encrypted,
  // the fingerprint is kept in the data folder's own file, and the next
  // connection asks nothing.
  const certificates = join(appData, "known_certificates");
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_TLS_PORT}\nprotocol: telnet\ntelnet_tls: true\n`,
  );
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  // The file was read again: the host editor shows the switch on.
  await openHostEditor(evaluate);
  await until("the telnet_tls setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-telnet_tls]`)})?.value === "on"`,
    ),
  );
  await closeHostEditor(evaluate);
  await doubleClick(hostRow);
  const certificateCard = `${SHOWN_SESSION} [data-tls-certificate]`;
  await until("the TLS certificate card", () => exists(certificateCard));
  const fingerprint = (
    await text(`${certificateCard} [data-fingerprint=presented]`)
  ).trim();
  if (!/^SHA256:([0-9A-F]{2}:){31}[0-9A-F]{2}$/.test(fingerprint)) {
    fail(`the certificate card shows the fingerprint "${fingerprint}"`);
  }
  if (
    !(await text(`${certificateCard} [data-tls-reason]`)).includes(
      "self-signed",
    )
  ) {
    fail(
      "the certificate card does not say why the certificate is not trusted",
    );
  }
  await screenshot("telnet-tls-certificate");
  await mouseClick(
    evaluate,
    `${certificateCard} [data-decision=trustAndRemember]`,
  );
  await loginPrompt();
  if (await exists(marker)) {
    fail("the telnet session over TLS is marked unencrypted");
  }
  const remembered = await until("the remembered certificate", () =>
    existsSync(certificates) ? readFileSync(certificates, "utf8") : null,
  );
  if (!remembered.includes(`[127.0.0.1]:${TELNET_TLS_PORT} ${fingerprint}`)) {
    fail(`the certificates file holds "${remembered}"`);
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  await doubleClick(hostRow);
  await loginPrompt();
  if (await exists(certificateCard)) {
    fail("a remembered certificate was asked about again");
  }
  step(
    "a telnet session over TLS showed the self-signed certificate, trusted it once asked, and connected encrypted",
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  // A workspace's CA file (#133) is asked about before its first use, with
  // its path, the hash of its contents and its authority, Cancel focused;
  // Cancel does not connect, Approve and remember does, and the approval
  // holds until the file's contents change.
  const caFile = join(workspace, "Lab", "lab-ca.pem");
  const caPem = await until("the test server's CA file", () =>
    existsSync(labCaFile) ? readFileSync(labCaFile, "utf8") : null,
  );
  writeFileSync(caFile, caPem);
  const contentsHash = (text) =>
    `SHA256:${createHash("sha256")
      .update(text)
      .digest("hex")
      .toUpperCase()
      .match(/../g)
      .join(":")}`;
  const caFingerprint = `SHA256:${new X509Certificate(caPem).fingerprint256}`;
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_TLS_CA_PORT}\nprotocol: telnet\ntelnet_tls: true\ntls_ca_file: Lab/lab-ca.pem\n`,
  );
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await openHostEditor(evaluate);
  await until("the tls_ca_file setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-tls_ca_file]`)})?.value === "Lab/lab-ca.pem"`,
    ),
  );
  await closeHostEditor(evaluate);
  const caCard = `${SHOWN_SESSION} [data-ca-file]`;
  const askedAbout = async (contents) => {
    await doubleClick(hostRow);
    await until("the CA file card, its buttons ready", () =>
      exists(`${caCard} [data-decision=cancel]:not(:disabled)`),
    );
    const shownPath = (await text(`${caCard} [data-ca-file-path]`)).trim();
    if (!shownPath.endsWith("lab-ca.pem") || !shownPath.includes("Lab")) {
      fail(`the CA file card shows the path "${shownPath}"`);
    }
    const shownHash = (
      await text(`${caCard} [data-fingerprint=presented]`)
    ).trim();
    if (shownHash !== contentsHash(contents)) {
      fail(
        `the CA file card shows the hash "${shownHash}", not ${contentsHash(contents)}`,
      );
    }
    const authority = await text(`${caCard} [data-ca-file-authority]`);
    if (
      !authority.includes("CN=enodix smoke lab CA") ||
      !authority.includes(caFingerprint)
    ) {
      fail(`the CA file card shows the authority "${authority}"`);
    }
    await until("Cancel focused on the CA file card", () =>
      evaluate(
        `document.activeElement?.matches(${JSON.stringify(`${caCard} [data-decision=cancel]`)}) === true`,
      ),
    );
  };
  await askedAbout(caPem);
  await screenshot("telnet-tls-ca-file");
  await mouseClick(evaluate, `${caCard} [data-decision=cancel]`);
  await until("the session refused for the unapproved CA file", async () =>
    (await text(`${SHOWN_SESSION} [data-session-ended]`)).includes(
      "CA file was not approved",
    ),
  );
  await newConnection();
  await askedAbout(caPem);
  await mouseClick(evaluate, `${caCard} [data-decision=trustAndRemember]`);
  await loginPrompt();
  if (await exists(marker)) {
    fail("the telnet session over TLS with a CA file is marked unencrypted");
  }
  const approvals = readFileSync(join(appData, "approvals.json"), "utf8");
  if (!approvals.includes(contentsHash(caPem))) {
    fail(`the CA file's approval is not kept: ${approvals}`);
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  await doubleClick(hostRow);
  await loginPrompt();
  if (await exists(caCard)) fail("an approved CA file was asked about again");
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  // Changed contents (a `git pull`): asked again.
  const changedPem = `${caPem}${caPem}`;
  writeFileSync(caFile, changedPem);
  await askedAbout(changedPem);
  await mouseClick(evaluate, `${caCard} [data-decision=cancel]`);
  await until("the session refused for the changed CA file", async () =>
    (await text(`${SHOWN_SESSION} [data-session-ended]`)).includes(
      "CA file was not approved",
    ),
  );
  await newConnection();
  rmSync(caFile, { force: true });
  step(
    "a workspace's CA file was asked about with its path, hash and authority, refused on Cancel, approved and remembered, and asked about again once changed",
  );

  // A workspace's anti-idle text (#340) is asked about before a session
  // first types it, written out, Do not send focused, the production mark
  // shown; Always send keeps it by its hash, and the next session to the
  // host is not asked again.
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\nenvironment: production\nanti_idle: 600\nanti_idle_send: "smoke idle"\n`,
  );
  // Once the workspace has read the change.
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await openHostEditor(evaluate);
  await until("the anti_idle_send setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-anti_idle_send]`)})?.value === "smoke idle"`,
    ),
  );
  await closeHostEditor(evaluate);
  const antiIdleCard = `${SHOWN_SESSION} [data-anti-idle=production]`;
  await doubleClick(hostRow);
  await until("the anti-idle card, its buttons ready", () =>
    exists(`${antiIdleCard} [data-decision=cancel]:not(:disabled)`),
  );
  const shownText = (
    await text(`${antiIdleCard} [data-anti-idle-text]`)
  ).trim();
  if (shownText !== "smoke␠idle") {
    fail(`the anti-idle card shows the text "${shownText}"`);
  }
  if (!(await exists(`${antiIdleCard} [data-anti-idle-production]`))) {
    fail("the anti-idle card does not say the host is production");
  }
  await until("Do not send focused on the anti-idle card", () =>
    evaluate(
      `document.activeElement?.matches(${JSON.stringify(`${antiIdleCard} [data-decision=cancel]`)}) === true`,
    ),
  );
  await screenshot("anti-idle-text");
  await mouseClick(
    evaluate,
    `${antiIdleCard} [data-decision=trustAndRemember]`,
  );
  await loginPrompt();
  const antiIdleHash = createHash("sha256").update("smoke idle").digest("hex");
  const keptAntiIdle = readFileSync(join(appData, "approvals.json"), "utf8");
  if (!keptAntiIdle.includes(antiIdleHash)) {
    fail(`the anti-idle text's approval is not kept: ${keptAntiIdle}`);
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  await doubleClick(hostRow);
  await loginPrompt();
  if (await exists(`${SHOWN_SESSION} [data-anti-idle]`)) {
    fail("an approved anti-idle text was asked about again");
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  step(
    "a workspace's anti-idle text was asked about, written out and marked production, before it was typed, and approved once for good",
  );

  // Break where the session has none of its own (#136): Send break shows
  // the host's break sequence first, types nothing on Do not send, and
  // types it once approved, for good without asking again. A raw session
  // to the telnet server, which echoes what it is typed.
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: raw\nbreak_sequence: "~b"\n`,
  );
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await openHostEditor(evaluate);
  await until("the break_sequence setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-break_sequence]`)})?.value === "~b"`,
    ),
  );
  await closeHostEditor(evaluate);
  await doubleClick(hostRow);
  await loginPrompt();
  const breakCard = `${SHOWN_SESSION} [data-break-check]`;
  const askBreak = async () => {
    await sessionAction(evaluate, "send-break");
    await until("the break card, its buttons ready", () =>
      exists(`${breakCard} [data-break-answer=cancel]:not(:disabled)`),
    );
  };
  const breakCardGone = () =>
    until("the break card gone", async () => !(await exists(breakCard)));
  await askBreak();
  const shownBreak = (await text(`${breakCard} [data-break-text]`)).trim();
  if (shownBreak !== "~b") {
    fail(`the break card shows the text "${shownBreak}"`);
  }
  await until("Do not send focused on the break card", () =>
    evaluate(
      `document.activeElement?.matches(${JSON.stringify(`${breakCard} [data-break-answer=cancel]`)}) === true`,
    ),
  );
  await screenshot("break-sequence");
  await mouseClick(evaluate, `${breakCard} [data-break-answer=cancel]`);
  await breakCardGone();
  if ((await screen()).includes("~b")) {
    fail("the break sequence was typed after Do not send");
  }
  await askBreak();
  await mouseClick(evaluate, `${breakCard} [data-break-answer=always]`);
  await breakCardGone();
  await until("the break sequence typed", async () =>
    (await screen()).includes("~b"),
  );
  await sessionAction(evaluate, "send-break");
  await until("the approved break sequence typed without asking", async () =>
    (await screen()).includes("~b~b"),
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  step(
    "Send break on a session with no break of its own showed the host's break sequence, typed nothing on Do not send, and typed it once approved",
  );

  // Through a proxy (#127): a SOCKS5 proxy here carries the telnet
  // connection, and is sent the device's name to resolve (nothing else
  // resolves it). The host's details, the host editor and the session's
  // header say the proxy.
  const proxiedName = "console-sw.proxy.smoke";
  const proxied = [];
  const socksProxy = createTcpServer((client) => {
    client.on("error", () => {});
    client.once("data", (hello) => {
      if (hello[0] !== 5) return client.destroy();
      client.write(Buffer.from([5, 0]));
      client.once("data", (request) => {
        // CONNECT to a name: version, command, reserved, type 3, length,
        // the name, the port.
        if (request[1] !== 1 || request[3] !== 3) return client.destroy();
        const length = request[4];
        const name = request.subarray(5, 5 + length).toString();
        const port = request.readUInt16BE(5 + length);
        proxied.push(`${name}:${port}`);
        if (name !== proxiedName) {
          client.end(Buffer.from([5, 4, 0, 1, 0, 0, 0, 0, 0, 0]));
          return;
        }
        const upstream = tcpConnect(port, "127.0.0.1", () => {
          client.write(Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 0]));
          client.pipe(upstream);
          upstream.pipe(client);
        });
        upstream.on("error", () => client.destroy());
        client.on("close", () => upstream.destroy());
      });
    });
  });
  await new Promise((resolve) => socksProxy.listen(0, "127.0.0.1", resolve));
  const socksUrl = `socks5://127.0.0.1:${socksProxy.address().port}`;
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: ${proxiedName}\nport: ${TELNET_PORT}\nprotocol: telnet\nproxy: ${socksUrl}\n`,
  );
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the proxy in the host's details", async () =>
    (await text(".side [data-details-proxy]")).includes(socksUrl),
  );
  await openHostEditor(evaluate);
  await until("the proxy setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-proxy]`)})?.value === ${JSON.stringify(socksUrl)}`,
    ),
  );
  await closeHostEditor(evaluate);
  await doubleClick(hostRow);
  await loginPrompt();
  await until("via proxy in the session's header", async () =>
    (await text(`${SHOWN_SESSION} [data-session-proxy]`)).includes(
      `via proxy ${socksUrl}`,
    ),
  );
  if (!proxied.includes(`${proxiedName}:${TELNET_PORT}`)) {
    fail(`the proxy was asked for ${JSON.stringify(proxied)}`);
  }
  await screenshot("proxy-session");
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  socksProxy.close();
  step(
    "a telnet session went through a SOCKS5 proxy that resolved the device's name, and the details, the host editor and the header said so",
  );

  // Through a proxy command (#127): a relay run by this Node, asked about
  // first with its exact program and arguments, Cancel focused. Cancel
  // runs nothing; Always run carries the session and is kept; a changed
  // command asks again. The relay is given its folder, not its log: a
  // file an argument names is part of the approval, and the log changes
  // with each run.
  const relayFolder = mkdtempSync(join(osTmpdir(), "enodix-smoke-relay-"));
  const relayScript = join(relayFolder, "relay.mjs");
  const relayLog = join(relayFolder, "started.log");
  writeFileSync(
    relayScript,
    [
      'import { connect } from "node:net";',
      'import { appendFileSync } from "node:fs";',
      'import { join } from "node:path";',
      "const [folder, host, port] = process.argv.slice(2);",
      'appendFileSync(join(folder, "started.log"), `${process.pid} ${host}:${port}\\n`);',
      "const socket = connect(Number(port), host, () => {",
      "  process.stdin.pipe(socket);",
      "  socket.pipe(process.stdout);",
      "});",
      'socket.on("error", (error) => {',
      "  process.stderr.write(`relay: ${error.message}\\n`);",
      "  process.exit(1);",
      "});",
      'socket.on("close", () => process.exit(0));',
      "",
    ].join("\n"),
  );
  const relayCommand = (extra) =>
    `"${process.execPath}" "${relayScript}" "${relayFolder}"${extra} %h %p`;
  const relayHost = (extra) =>
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\nproxy_command: '${relayCommand(extra)}'\n`;
  const relayStarts = () =>
    existsSync(relayLog)
      ? readFileSync(relayLog, "utf8").split("\n").filter(Boolean)
      : [];
  const commandCard = `${SHOWN_SESSION} [data-proxy-command]`;
  // Asked about before anything runs: a relay start while waiting for the
  // card is a command run without asking.
  const askedToRun = async () => {
    const startedBefore = relayStarts().length;
    await doubleClick(hostRow);
    await until(
      "the proxy command card, its buttons ready",
      async () =>
        relayStarts().length !== startedBefore ||
        exists(`${commandCard} [data-decision=cancel]:not(:disabled)`),
    );
    if (relayStarts().length !== startedBefore) {
      fail(
        `the proxy command ran without asking: ${relayStarts().slice(startedBefore)}`,
      );
    }
    const program = (
      await text(`${commandCard} [data-proxy-command-program]`)
    ).trim();
    if (program !== process.execPath) {
      fail(`the proxy command card shows the program "${program}"`);
    }
    const args = await evaluate(
      `[...document.querySelectorAll(${JSON.stringify(`${commandCard} [data-proxy-command-arg]`)})].map((arg) => arg.textContent)`,
    );
    const expected = [
      relayScript,
      relayFolder,
      "127.0.0.1",
      String(TELNET_PORT),
    ];
    if (
      JSON.stringify(args.filter((arg) => arg !== "--again")) !==
      JSON.stringify(expected)
    ) {
      fail(
        `the proxy command card shows the arguments ${JSON.stringify(args)}`,
      );
    }
    await until("Cancel focused on the proxy command card", () =>
      evaluate(
        `document.activeElement?.matches(${JSON.stringify(`${commandCard} [data-decision=cancel]`)}) === true`,
      ),
    );
  };
  writeFileSync(hostFile, relayHost(""));
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the proxy command in the host's details", async () =>
    (await text(".side [data-details-proxy]")).includes("command "),
  );
  await openHostEditor(evaluate);
  await until("the proxy_command setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-proxy_command]`)})?.value === ${JSON.stringify(relayCommand(""))}`,
    ),
  );
  await closeHostEditor(evaluate);
  await askedToRun();
  await screenshot("proxy-command-card");
  await mouseClick(evaluate, `${commandCard} [data-decision=cancel]`);
  await until("the session refused for the proxy command not run", async () =>
    (await text(`${SHOWN_SESSION} [data-session-ended]`)).includes(
      "was not run",
    ),
  );
  if (relayStarts().length !== 0) {
    fail(`the proxy command ran although refused: ${relayStarts()}`);
  }
  await newConnection();
  await askedToRun();
  await mouseClick(evaluate, `${commandCard} [data-decision=trustAndRemember]`);
  await loginPrompt();
  if (relayStarts().length !== 1) {
    fail(`the proxy command started ${relayStarts().length} times`);
  }
  const keptCommands =
    JSON.parse(readFileSync(join(appData, "approvals.json"), "utf8"))
      .proxyCommands ?? [];
  if (!keptCommands.some((kept) => kept.program === process.execPath)) {
    fail(
      `the proxy command's approval is not kept: ${JSON.stringify(keptCommands)}`,
    );
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  await doubleClick(hostRow);
  await loginPrompt();
  if (await exists(commandCard)) {
    fail("an approved proxy command was asked about again");
  }
  await sessionAction(evaluate, "disconnect");
  await newConnection();
  // Changed (another argument): asked again, and Cancel runs nothing.
  const startedBefore = relayStarts().length;
  writeFileSync(hostFile, relayHost(" --again"));
  // Opened only once live reload has read the changed file: before that,
  // the host is still the approved command, which rightly runs.
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the changed proxy command in the host's details", async () =>
    (await text(".side [data-details-proxy]")).includes("--again"),
  );
  await askedToRun();
  const changedArgs = await evaluate(
    `[...document.querySelectorAll(${JSON.stringify(`${commandCard} [data-proxy-command-arg]`)})].map((arg) => arg.textContent)`,
  );
  if (!changedArgs.includes("--again")) {
    fail(
      `the card for the changed command shows ${JSON.stringify(changedArgs)}`,
    );
  }
  await mouseClick(evaluate, `${commandCard} [data-decision=cancel]`);
  await until("the session refused for the changed proxy command", async () =>
    (await text(`${SHOWN_SESSION} [data-session-ended]`)).includes(
      "was not run",
    ),
  );
  if (relayStarts().length !== startedBefore) {
    fail("the changed proxy command ran although refused");
  }
  await newConnection();
  rmSync(relayFolder, { recursive: true, force: true });
  step(
    "a proxy command was asked about with its program and arguments, ran nothing on Cancel, carried a telnet session once always run, and was asked about again once changed",
  );

  // Answered from the credential profile (#131): with `answer_login` on,
  // the session answers the device's username and password questions once
  // each, and the header says so, never with the secret.
  writeFileSync(
    hostFile,
    `name: console-sw\naddress: 127.0.0.1\nport: ${TELNET_PORT}\nprotocol: telnet\ncredential_profile: lab-login\nanswer_login: true\nenter_enable: true\n`,
  );
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  // The file was read again: its profile is in the sheet. The settings
  // themselves are in the host editor.
  await until("the host's profile in its details", async () =>
    (await text(".side")).includes("lab-login"),
  );
  await openHostEditor(evaluate);
  await until("the answer_login setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-answer_login]`)})?.value === "on"`,
    ),
  );
  // Enable mode after the login (#131) has its own row. This host has no
  // platform, so no privilege command: only the login is answered.
  await until("the enter_enable setting in the host editor", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(`${HOST_EDITOR} [name=setting-enter_enable]`)})?.value === "on"`,
    ),
  );
  await closeHostEditor(evaluate);
  step("the host editor shows answer_login and enter_enable on");
  await doubleClick(hostRow);
  const answered = `${SHOWN_SESSION} [data-login-answered=password]`;
  // The file was written outside the app: a stored password that last went
  // another way (over SSH), or with another profile, is asked about before
  // it is answered over telnet (#343). Confirmed, it goes.
  const wayCheck = ".slot.connect [data-address-check]";
  await until(
    "the login answered, or asked about first",
    async () => (await exists(wayCheck)) || (await exists(answered)),
  );
  if (await exists(wayCheck)) {
    // The bottom card of waiting logins lists it too: Not now, so it covers
    // nothing of the small window's question.
    if (await exists("[data-logins-waiting]")) {
      await mouseClick(evaluate, "[data-logins-waiting-action=dismiss]");
      await until(
        "the bottom notice of waiting logins dismissed",
        async () => !(await exists("[data-logins-waiting]")),
      );
    }
    await mouseClick(evaluate, `${wayCheck} [data-address-check=go]`);
  }
  await until("the Login answered marker", () => exists(answered));
  // The profile's username may be another than the device's by now (the
  // credential profile steps change it): either the device's prompt, or
  // its refusal and a username question left to the user.
  const outcome = await until(
    "the device's prompt or its refusal",
    async () => {
      const shown = await screen();
      if (shown.includes("test-telnet>")) return "logged in";
      if (/Login invalid[\s\S]*Username:\s*$/.test(shown)) return "refused";
      return null;
    },
  );
  if ((await screen()).includes(PASSWORD)) fail("the password was shown");
  if (!(await text(answered)).includes("Login answered"))
    fail(`the marker says "${await text(answered)}"`);
  if (outcome === "refused") {
    // Asked again: not answered a second time.
    const before = await screen();
    await new Promise((resolve) => setTimeout(resolve, 1500));
    if ((await screen()) !== before)
      fail("a login question asked again was answered again");
  }
  await screenshot("telnet-login-answered");
  step(
    `a telnet login was answered from the credential profile (${outcome}), the header saying so`,
  );
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  rmSync(hostFile);
  await until(
    "the telnet host gone from the tree",
    async () => !(await exists(hostRow)),
  );
}

/** ZMODEM (#135): a device's `sz` (the test server's shell runs it as a
 * device of `support::zmodem`) is offered under the terminal, and nothing
 * starts by itself; Refuse tells the program to stop and its prompt
 * returns. One offer only: after a refusal none follows for half a minute,
 * whichever way (the interface tests cover the bar for `rz`). Taking an
 * offer up opens a native folder or file dialog, which the smoke test
 * cannot drive: the core's tests cover the transfers themselves. */
export async function zmodemOffers({
  type,
  evaluate,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  // The screen ends at a prompt: the device's program is gone.
  const atPrompt = async () => (await screen()).trimEnd().endsWith("test-ssh$");
  await type("sz\r");
  const offer = `${SHOWN_SESSION} [data-zmodem-offer=receive]`;
  await until("the offer for sz", () => exists(offer));
  if (await exists(`${SHOWN_SESSION} [data-transfer]`)) {
    fail("sz started a transfer by itself");
  }
  if (await exists("[data-modem-form]")) {
    fail("sz opened the transfer form by itself");
  }
  await screenshot("zmodem-offer");
  await mouseClick(evaluate, `${offer} [data-zmodem-refuse]`);
  await until("the offer for sz gone", async () => !(await exists(offer)));
  await until("the prompt after refusing sz", atPrompt);
  step(
    "a device's sz is offered under the terminal, starts nothing, and Refuse stops it",
  );
}

/** Serial consoles: the quick-connect form lists the detected ports with
 * their adapters and can refresh them, defaults to 9600 8N1, and opens a
 * port without an inventory host; a serial host opens its own port on
 * double-click. The smoke machine has no port to talk to, so the sessions
 * open a port that does not exist and the failure names it (break and
 * unplug need a real adapter). */
export async function serial({
  evaluate,
  text,
  click,
  fillForm,
  doubleClick,
  status,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const value = (selector) =>
    evaluate(`document.querySelector(${JSON.stringify(selector)}).value`);
  const missingPort = "COM250";
  const failure = `Closed: cannot open the serial port ${missingPort}`;

  // A session may be in front, in a run without the areas before this one.
  if (!(await exists("[data-quick-mode]"))) {
    await clickOn("[data-tab-bar] [data-new-tab]");
  }
  await until("the quick-connect form", () => exists("[data-quick-mode]"));
  await clickOn("[data-quick-mode=serial]");
  await until("the serial port list", async () => {
    const listed = await exists("[data-serial-port]");
    return listed || (await exists("[data-serial-none]"));
  });
  const ports = await evaluate(
    `[...document.querySelectorAll("[data-serial-port]")].map((b) => b.textContent.trim().replace(/\s+/g, " "))`,
  );
  await clickOn("[data-quick-serial] [data-serial-refresh]");
  await until("the refreshed list", async () => {
    const refreshing = await evaluate(
      `document.querySelector("[data-quick-serial] [data-serial-refresh]").disabled`,
    );
    return !refreshing && (await exists("[data-serial-ports]"));
  });
  if (ports.length > 0) {
    await clickOn(`[data-serial-port="${ports[0].split(" ")[0]}"]`);
    if ((await value("[name=serial-port]")) !== ports[0].split(" ")[0]) {
      fail("picking a detected port did not choose it");
    }
  }
  const defaults = [
    await value("[name=baud-rate]"),
    await value("[name=data-bits]"),
    await value("[name=parity]"),
    await value("[name=stop-bits]"),
    await value("[name=flow-control]"),
  ].join(" ");
  if (defaults !== "9600 8 none 1 none") {
    fail(
      `the serial defaults are ${defaults}, not 9600 8N1 without flow control`,
    );
  }
  await screenshot("serial-quick-connect");
  step(
    `the serial form lists ${ports.length ? ports.join(", ") : "no ports"} (refreshable), defaulting to 9600 8N1`,
  );

  await fillForm({ "serial-port": missingPort }, "[data-quick-serial]");
  await until(`"${failure}"`, async () => (await status()).startsWith(failure));
  if (await exists(`${SHOWN_SESSION} [data-unencrypted]`)) {
    fail("a serial session is marked unencrypted");
  }
  step(
    `a serial port opened without a host; a missing one is named: "${await status()}"`,
  );
  await click("New connection");

  // A host whose protocol is serial opens its own port and line settings,
  // with no credentials prompt.
  const hostRow = 'nav [data-host="Lab/serial-sw.yaml"]';
  const hostFile = join(workspace, "Lab", "serial-sw.yaml");
  writeFileSync(
    hostFile,
    `name: serial-sw\naddress: 192.0.2.50\nprotocol: serial\nserial:\n  port: ${missingPort}\n  baud_rate: 115200\n`,
  );
  await until("the serial host in the tree", () => exists(hostRow));
  await clickOn(hostRow);
  await showDetails(evaluate);
  await openHostEditor(evaluate);
  await until("its serial port in the host editor", async () =>
    (await text(`${HOST_EDITOR} [data-origin="serial.port"]`)).includes(
      `${missingPort} · `,
    ),
  );
  await closeHostEditor(evaluate);
  await doubleClick(hostRow);
  await until(`"${failure}" for the host`, async () =>
    (await status()).startsWith(failure),
  );
  if (await exists("main input[name=password]")) {
    fail("a serial host asked for credentials");
  }
  step("double-clicking a serial host opened the port its settings name");
  await click("New connection");
  rmSync(hostFile);
  await until(
    "the serial host gone from the tree",
    async () => !(await exists(hostRow)),
  );
}
