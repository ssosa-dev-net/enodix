// Areas of the end-to-end smoke test (scripts/smoke.mjs). The screens that came with 0.8.0: a local shell, port forwards, reconnecting,
// key bindings, the system's ssh client.

import {
  existsSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import {
  connect as tcpConnect,
  createServer as createTcpServer,
} from "node:net";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CTRL,
  FORWARD_PORT,
  PREFERENCES,
  SHIFT,
  SHOWN_SESSION,
  SMALL_GROUP_PORT,
  SSH_PORT,
  UNSUPPORTED_PORT,
  appData,
  checkHeaderLine,
  clickButton,
  closePreferences,
  closeTabOf,
  connections,
  fail,
  menuEntries,
  mouseClick,
  mouseClickElement,
  openPreferences,
  paletteChoose,
  pressKey,
  reachable,
  readClipboard,
  sessionAction,
  systemSshOnPath,
  systemSshRuns,
  until,
  workspace,
  writeClipboard,
} from "./helpers.mjs";

const ALT = 1;

/** Every file below `folder` (paths relative to it), without reading any. */
function pathsBelow(folder, prefix = "") {
  if (!existsSync(folder)) return [];
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory()
      ? pathsBelow(join(folder, entry.name), `${prefix}${entry.name}/`)
      : [`${prefix}${entry.name}`],
  );
}

/** What a TCP connection to `port` of this computer reads until it closes;
 * rejects if it is refused. */
export function readFromPort(port) {
  return new Promise((resolve, reject) => {
    const socket = tcpConnect(port, "127.0.0.1");
    let read = "";
    socket.setTimeout(10_000, () => {
      socket.destroy();
      reject(new Error(`nothing more from port ${port} within 10 s: ${read}`));
    });
    socket.on("data", (chunk) => (read += chunk.toString()));
    socket.on("end", () => resolve(read));
    socket.on("error", reject);
  });
}

/** What a connection to 127.0.0.1:`targetPort` through the SOCKS5 proxy on
 * `proxyPort` reads until it closes (no authentication, CONNECT). */
export function readThroughSocks(proxyPort, targetPort) {
  return new Promise((resolve, reject) => {
    const socket = tcpConnect(proxyPort, "127.0.0.1");
    let stage = "greeting";
    let buffer = Buffer.alloc(0);
    socket.setTimeout(10_000, () => {
      socket.destroy();
      reject(new Error(`the SOCKS proxy stalled at its ${stage}`));
    });
    socket.on("connect", () => socket.write(Buffer.from([5, 1, 0])));
    socket.on("data", (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      if (stage === "greeting" && buffer.length >= 2) {
        if (buffer[0] !== 5 || buffer[1] !== 0) {
          socket.destroy();
          reject(new Error(`the SOCKS greeting was answered ${buffer[1]}`));
          return;
        }
        buffer = buffer.subarray(2);
        stage = "request";
        socket.write(
          Buffer.from([
            5,
            1,
            0,
            1,
            127,
            0,
            0,
            1,
            targetPort >> 8,
            targetPort & 255,
          ]),
        );
      }
      if (stage === "request" && buffer.length >= 10) {
        if (buffer[1] !== 0) {
          socket.destroy();
          reject(new Error(`the SOCKS request was answered ${buffer[1]}`));
          return;
        }
        buffer = buffer.subarray(10);
        stage = "data";
      }
    });
    socket.on("end", () =>
      stage === "data"
        ? resolve(buffer.toString())
        : reject(new Error(`the SOCKS proxy closed at its ${stage}`)),
    );
    socket.on("error", reject);
  });
}

/**
 * The screens that came with 0.8.0, as a user sees them: a local shell
 * (quick connect and the palette), a host's port forwards, the agent
 * forwarding question, automatic reconnect, moved key bindings and a
 * snippet key, colour schemes, and the system's ssh client offered for a
 * device the app cannot negotiate with. The serial file transfer needs a
 * serial port, which the smoke test has none of.
 */
export async function screensOf080({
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
  const shown = (selector) => `${SHOWN_SESSION} ${selector}`;
  const hasButton = (label) =>
    evaluate(
      `[...document.querySelectorAll("button")].some((b) => b.textContent.trim() === ${JSON.stringify(label)} && b.checkVisibility())`,
    );
  // Ends the session shown and goes back to the connect view.
  const closeShown = async () => {
    await sessionAction(evaluate, "disconnect");
    await until("the session closed", async () =>
      (await status()).startsWith("Closed"),
    );
    await until("the New connection button", () => hasButton("New connection"));
    await clickButton(evaluate, "New connection", SHOWN_SESSION);
    await until("the connect view", () => exists(".slot.connect"));
  };
  // Leaves the session shown whether or not it has ended by itself: by
  // Disconnect while it is open, by its own New connection once it has
  // ended (in Windows Sandbox the lent ssh exits at once, #265).
  const leaveShown = async () => {
    try {
      await closeShown();
    } catch (error) {
      if (!(await status()).startsWith("Closed")) throw error;
      // The session's menu may still be open.
      await pressKey(evaluate, "Escape", "Escape");
      await until(
        "the menu closed",
        async () => !(await exists("[data-session-actions]")),
      );
      await until("the New connection button", () =>
        hasButton("New connection"),
      );
      await clickButton(evaluate, "New connection", SHOWN_SESSION);
      await until("the connect view", () => exists(".slot.connect"));
    }
  };
  const connected = async (prompt = "test-ssh$") => {
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the shell prompt", async () =>
      (await screen()).includes(prompt),
    );
  };
  // Hosts in the Lab folder (its port is the test server's), logging in
  // with the agent profile `agentAndKeyboardInteractive` made, which uses
  // the test server's agent (the app's SSH_AUTH_SOCK), never the user's.
  const labHost = async (name, extra = "") => {
    const file = join(workspace, "Lab", `${name}.yaml`);
    writeFileSync(
      file,
      `name: ${name}\naddress: 127.0.0.1\ncredential_profile: agent-login\n${extra}`,
    );
    const row = `nav [data-host="Lab/${name}.yaml"]`;
    await until(`${name} in the tree`, () => exists(row));
    return { file, row };
  };
  const removeHost = async ({ file, row }) => {
    rmSync(file);
    await until(`${row} gone from the tree`, async () => !(await exists(row)));
  };
  // ---- The questions before a workspace's local and dynamic forwards
  // open (#98), for the host `fwd-r1` below (`web: L FORWARD_PORT:...`,
  // `proxy: D 0`): each in turn, before the session connects, naming
  // where this computer listens and what it reaches; nothing listens
  // until answered. Both are opened for this session.
  const workspaceForwardQuestions = async ({ targetPort }) => {
    const card = (name) => `${SHOWN_SESSION} [data-remote-question=${name}]`;
    await until("the local forward's question", () =>
      exists(`${card("web")} [data-decision=openThisSession]:not(:disabled)`),
    );
    if ((await status()) === "Connected") {
      fail("the local forward's question came after the session connected");
    }
    const web = await evaluate(`(() => {
      const card = document.querySelector(${JSON.stringify(card("web"))});
      const text = (marker) => card.querySelector(marker)?.textContent.trim();
      return {
        kind: card.dataset.forwardQuestionKind,
        listen: text("[data-remote-question-listen]"),
        target: text("[data-remote-question-target]"),
        anyone: text("[data-forward-question-anyone]"),
      };
    })()`);
    if (
      web.kind !== "local" ||
      web.listen !== `127.0.0.1:${FORWARD_PORT}` ||
      web.target !== `127.0.0.1:${targetPort}` ||
      !/Any program on this computer/.test(web.anyone ?? "")
    ) {
      fail(`the local forward's question: ${JSON.stringify(web)}`);
    }
    // Not listening while it asks.
    const early = await readFromPort(FORWARD_PORT).then(
      () => "connected",
      (error) => error.code,
    );
    if (early !== "ECONNREFUSED") {
      fail(`the local forward listened before it was approved: ${early}`);
    }
    await screenshot("local-forward-question");
    await mouseClick(
      evaluate,
      `${card("web")} [data-decision=openThisSession]`,
    );
    await until("the SOCKS proxy's question", () =>
      exists(`${card("proxy")} [data-decision=openThisSession]:not(:disabled)`),
    );
    const proxy = await evaluate(`(() => {
      const card = document.querySelector(${JSON.stringify(card("proxy"))});
      return {
        kind: card.dataset.forwardQuestionKind,
        title: card.querySelector("h2")?.textContent.trim(),
        anyone: card.querySelector("[data-forward-question-anyone]")?.textContent.trim(),
      };
    })()`);
    if (
      proxy.kind !== "dynamic" ||
      !/SOCKS proxy/.test(proxy.title ?? "") ||
      !/no login/.test(proxy.anyone ?? "")
    ) {
      fail(`the SOCKS proxy's question: ${JSON.stringify(proxy)}`);
    }
    await mouseClick(
      evaluate,
      `${card("proxy")} [data-decision=openThisSession]`,
    );
    step(
      "a workspace's local forward and SOCKS proxy each asked before the session connected, and did not listen until opened",
    );
  };

  // ---- The same host's forwards without a terminal (#126), from its
  // context menu: a tab of their own that asks what the terminal asked
  // (nothing was remembered), opens no session, carries both, stops and
  // starts one, and closes every port with the tab. Then the palette's
  // action, which brings the open tab forward, and a host with none.
  const forwardsWithoutTerminal = async ({ forwarding, targetPort }) => {
    const id = "Lab/fwd-r1.yaml";
    const tab = `.slot.view [data-view=forwards][data-host="${id}"]`;
    const inTab = (selector) => `${tab} ${selector}`;
    const card = (name) => inTab(`[data-remote-question=${name}]`);
    const refused = (port) =>
      readFromPort(port).then(
        () => false,
        (error) => error.code === "ECONNREFUSED",
      );
    const fromMenu = async (row) => {
      await mouseClick(evaluate, row, { button: "right" });
      await until("Port forwards in the context menu", () =>
        exists("[role=menu] [data-menu=port-forwards]"),
      );
      await mouseClick(evaluate, "[role=menu] [data-menu=port-forwards]");
    };
    const rowText = (name) => text(inTab(`[data-forward-row=${name}]`));

    await fromMenu(forwarding.row);
    for (const name of ["web", "proxy"]) {
      await until(`the question about ${name} over the tab`, () =>
        exists(`${card(name)} [data-decision=openThisSession]:not(:disabled)`),
      );
      if (name === "web") {
        if (!(await refused(FORWARD_PORT)))
          fail("the tab's forward listened before it was approved");
        await screenshot("forwards-tab-question");
      }
      await mouseClick(
        evaluate,
        `${card(name)} [data-decision=openThisSession]`,
      );
    }
    await until("both forwards open in the tab", () =>
      exists(
        `${tab}[data-forwards-state=connected]:has([data-forward-row=web][data-forward-state=listening]):has([data-forward-row=proxy][data-forward-state=listening])`,
      ),
    );
    if (await exists("[data-forwards-marker]"))
      fail("forwards without a terminal opened a session");
    const proxyPort = Number(
      /SOCKS5 proxy on 127\.0\.0\.1:(\d+)/.exec(await rowText("proxy"))?.[1] ??
        0,
    );
    if (!proxyPort) fail(`the tab lists ${await rowText("proxy")}`);
    if ((await readFromPort(FORWARD_PORT)) !== "forward-target-ok\n")
      fail("the tab's local forward did not reach its target");
    if (
      (await readThroughSocks(proxyPort, targetPort)) !== "forward-target-ok\n"
    )
      fail("the tab's SOCKS proxy did not reach its target");
    await screenshot("forwards-tab");
    step(
      "a host's forwards opened in a tab without a terminal, after the terminal's questions, and both carried data",
    );

    await mouseClick(evaluate, inTab("[data-forward-stop=web]"));
    await until("Start offered for the stopped forward", () =>
      exists(inTab("[data-forward-start=web]")),
    );
    await until("the stopped forward's port closed", () =>
      refused(FORWARD_PORT),
    );
    await mouseClick(evaluate, inTab("[data-forward-start=web]"));
    await until("the forward open again", () =>
      exists(inTab("[data-forward-stop=web]")),
    );
    if ((await readFromPort(FORWARD_PORT)) !== "forward-target-ok\n")
      fail("the forward started again did not reach its target");

    // The palette names the selected host, and shows the tab it has.
    await mouseClick(evaluate, forwarding.row);
    await pressKey(evaluate, "k", "KeyK", 2);
    await until("the palette", () => exists("input[name=palette-query]"));
    await paletteChoose(
      evaluate,
      "port forwards",
      '[data-palette-command="item-port-forwards"]',
    );
    await until(
      "the palette closed",
      async () => !(await exists("input[name=palette-query]")),
    );
    const tabs = await evaluate(
      `document.querySelectorAll(${JSON.stringify(tab)}).length`,
    );
    if (tabs !== 1) fail(`the host has ${tabs} Port forwards tabs`);

    await closeTabOf(evaluate, tab);
    for (const port of [FORWARD_PORT, proxyPort])
      await until(`port ${port} closed with the tab`, () => refused(port));
    step(
      "one forward stopped and started again; the palette showed the same tab; closing it closed both ports",
    );

    const none = await labHost("fwd-none");
    await fromMenu(none.row);
    const noneTab =
      '.slot.view [data-view=forwards][data-host="Lab/fwd-none.yaml"]';
    await until("the host with no forwards said so", () =>
      exists(
        `${noneTab}[data-forwards-state=none] [data-forwards-action=edit-host]`,
      ),
    );
    await closeTabOf(evaluate, noneTab);
    await removeHost(none);
    step("a host with no forwards says so and offers its editor");
  };

  // ---- Local shell (#22), from quick connect's third mode.
  if (!(await exists(".slot.connect"))) await closeShown();
  await until("the connect view", () => exists(".slot.connect"));
  await mouseClick(evaluate, ".slot.connect [data-quick-mode=local]");
  await until("the local shell form", () =>
    exists(".slot.connect [data-quick-local] [data-open-local-shell]"),
  );
  // The computer's shells arrive a moment after the form (WSL is asked).
  const shells = await until(
    "this computer's shells listed",
    () =>
      evaluate(`(() => {
      const values = [...document.querySelectorAll(".slot.connect [name=local-shell] option")].map((o) => o.value);
      return values.includes("cmd") && values;
    })()`),
    30_000,
  );
  if (
    shells[0] !== "" ||
    !shells.some((id) => /^(pwsh|powershell)$/.test(id))
  ) {
    fail(`the shell choice lists ${JSON.stringify(shells)}`);
  }
  await screenshot("local-shell-form");
  await evaluate(`(() => {
    const select = document.querySelector(".slot.connect [name=local-shell]");
    select.value = "cmd";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  const logsBefore = pathsBelow(join(appData, "logs"));
  await mouseClick(evaluate, ".slot.connect [data-open-local-shell]");
  await until("the local session's tab", () =>
    exists(shown("[data-session-protocol=local]")),
  );
  // It starts in the workspace folder, which the prompt names.
  await until(
    "the Command Prompt's prompt",
    async () => /smoke-workspace>/.test(await screen()),
    30_000,
  );
  await type("echo smoke%ERRORLEVEL%x\r");
  await until("the command's output", async () =>
    /^smoke0x\s*$/m.test(await screen()),
  );
  if ((await text(shown("[data-session-protocol]"))).trim() !== "Local") {
    fail(
      `the local session's header says ${await text(shown("[data-session-protocol]"))}`,
    );
  }
  await checkHeaderLine(evaluate, SHOWN_SESSION, [
    "[data-session-protocol=local]",
  ]);
  await mouseClick(evaluate, shown("[data-session-menu]"));
  await until("the local session's menu", () => menuEntries(evaluate));
  const localEntries = await menuEntries(evaluate);
  if (localEntries.includes("multi-send")) {
    fail(
      `a local shell offers to join the multi-send group: ${JSON.stringify(localEntries)}`,
    );
  }
  await pressKey(evaluate, "Escape");
  await until(
    "the local session's menu closed",
    async () => (await menuEntries(evaluate)).length === 0,
  );
  const logsAfter = pathsBelow(join(appData, "logs"));
  const newLogs = logsAfter.filter((path) => !logsBefore.includes(path));
  if (newLogs.length > 0)
    fail(`the local shell was logged: ${newLogs.join(", ")}`);
  await screenshot("local-shell");
  step(
    "a local shell (Command Prompt) from quick connect showed its prompt in the workspace folder and ran a command; marked Local, not logged, no multi-send",
  );
  await closeShown();

  // Git Bash is listed by itself where Git for Windows is installed (#210).
  if (shells.includes("git-bash")) {
    await mouseClick(evaluate, ".slot.connect [data-quick-mode=local]");
    await until("Git Bash among the shells", () =>
      evaluate(
        `!!document.querySelector(".slot.connect [name=local-shell] option[value=git-bash]")`,
      ),
    );
    await evaluate(`(() => {
      const select = document.querySelector(".slot.connect [name=local-shell]");
      select.value = "git-bash";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await mouseClick(evaluate, ".slot.connect [data-open-local-shell]");
    await until(
      "Git Bash's prompt",
      async () => /^\$ *$/m.test(await screen()),
      40_000,
    );
    await type("echo git-$MSYSTEM-$((6*7))\r");
    await until("Git Bash's output", async () =>
      /^git-\w+-42\s*$/m.test(await screen()),
    );
    step("Git Bash was listed by itself, opened and ran a command");
    await closeShown();
  } else if (existsSync("C:/Program Files/Git/bin/bash.exe")) {
    fail(`Git Bash is installed and not listed: ${JSON.stringify(shells)}`);
  }

  // The palette's New local shell opens the default one (PowerShell).
  await mouseClick(evaluate, ".slot.connect [data-empty-pane=palette]");
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(
    evaluate,
    "local shell",
    '[data-palette-command="local-shell"]',
  );
  await until("the palette's local shell tab", () =>
    exists(shown("[data-session-protocol=local]")),
  );
  await until(
    "PowerShell's prompt",
    async () => /PS [^\n]*>/.test(await screen()),
    40_000,
  );
  await type('Write-Output ("ps" + "-ok")\r');
  await until("PowerShell's output", async () =>
    /^ps-ok\s*$/m.test(await screen()),
  );
  step("the palette's New local shell opened PowerShell, which ran a command");

  // A snippet of the workspace runs on this computer once the user said yes
  // to its text, and is not asked about again.
  const localSnippets = join(workspace, "_snippets.yaml");
  const snippetsBefore = existsSync(localSnippets)
    ? readFileSync(localSnippets, "utf8")
    : null;
  try {
    writeFileSync(
      localSnippets,
      `${snippetsBefore ?? ""}\nRuns here: 'Write-Output ("snip" + "-ok")'\n`,
    );
    const sendSnippet = async () => {
      await pressKey(evaluate, "k", "KeyK", CTRL);
      await paletteChoose(
        evaluate,
        ">Runs here",
        '[data-snippet-hit="Runs here"]',
      );
    };
    const outputs = async () =>
      ((await screen()).match(/^snip-ok\s*$/gm) ?? []).length;
    await sendSnippet();
    await until("the question about the snippet", () =>
      exists(shown('[data-snippet-here="Runs here"]')),
    );
    if ((await outputs()) > 0) fail("the snippet ran before the yes");
    await screenshot("snippet-here");
    await mouseClick(evaluate, shown("[data-snippet-here-answer=run]"));
    await until("the snippet's output", async () => (await outputs()) === 1);
    await sendSnippet();
    await until("its second output", async () => (await outputs()) === 2);
    step(
      "a workspace's snippet asked once, with its text, before it ran in a local shell",
    );
  } finally {
    if (snippetsBefore === null) rmSync(localSnippets, { force: true });
    else writeFileSync(localSnippets, snippetsBefore);
  }

  // A shell of the user's own (#210): refused while its program is not
  // there, then kept in this computer's preferences and in the palette.
  const preferencesText = () =>
    readFileSync(join(appData, "preferences.yaml"), "utf8");
  const ownForm = `${PREFERENCES} [data-own-shell-form]`;
  const saveOwn = async (fields) => {
    await evaluate(`(() => {
      for (const [name, value] of Object.entries(${JSON.stringify(fields)})) {
        const input = document.querySelector(${JSON.stringify(ownForm)} + " [name=own-shell-" + name + "]");
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    })()`);
    await mouseClick(evaluate, `${ownForm} button[type=submit]`);
  };
  await openPreferences(evaluate);
  await mouseClick(evaluate, `${PREFERENCES} [data-own-shell-add]`);
  await until("the own shell form", () => exists(ownForm));
  await saveOwn({
    name: "Smoke shell",
    program: "no-such-program-210",
    arguments: '/d /k "echo own shell ok"',
  });
  await until("the reason an own shell is refused", () =>
    exists(`${ownForm} [data-own-shell-error]`),
  );
  if (preferencesText().includes("no-such-program-210")) {
    fail("an own shell whose program is not there was saved");
  }
  await screenshot("own-shell-refused");
  await saveOwn({ program: "cmd" });
  const ownRow = `${PREFERENCES} [data-own-shell="Smoke shell"]`;
  await until("the own shell listed", () => exists(ownRow));
  if (!preferencesText().includes("echo own shell ok")) {
    fail(`the own shell is not in the preferences: ${preferencesText()}`);
  }
  if (
    !(await exists(
      `${PREFERENCES} [name=preference-local-shell] option[value="own:Smoke shell"]`,
    ))
  ) {
    fail("the own shell is not offered as the default local shell");
  }
  await screenshot("own-shell");
  await closePreferences(evaluate);
  await closeShown();

  await mouseClick(evaluate, ".slot.connect [data-empty-pane=palette]");
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(
    evaluate,
    "smoke shell",
    '[data-palette-command="local-shell:own:Smoke shell"]',
  );
  await until(
    "the own shell's output",
    async () => /^own shell ok\s*$/m.test(await screen()),
    30_000,
  );
  await openPreferences(evaluate);
  await until("the own shell's row", () => exists(ownRow));
  await mouseClick(evaluate, `${ownRow} [data-own-shell-remove]`);
  await until(
    "the own shell removed",
    async () =>
      !(await exists(ownRow)) && !preferencesText().includes("Smoke shell"),
  );
  await closePreferences(evaluate);
  step(
    "a local shell of the user's own was refused without its program, kept in the preferences, opened from the palette with its arguments and removed",
  );
  await closeShown();

  // ---- Port forwards (#21): a local forward to a port of the test's own
  // and a SOCKS proxy on any free port, both on loopback.
  const target = createTcpServer((socket) => socket.end("forward-target-ok\n"));
  await new Promise((resolve) => target.listen(0, "127.0.0.1", resolve));
  const targetPort = target.address().port;
  try {
    const forwarding = await labHost(
      "fwd-r1",
      `forwards:\n  web: L ${FORWARD_PORT}:127.0.0.1:${targetPort}\n  proxy: D 0\n`,
    );
    await doubleClick(forwarding.row);
    // A workspace's local and dynamic forwards ask first (#98).
    await workspaceForwardQuestions({ targetPort });
    await connected();
    const marker = shown("[data-forwards-marker]");
    await until(
      "the Forwarding 2 marker",
      async () => (await text(marker)).trim() === "Forwarding 2",
    );
    await checkHeaderLine(evaluate, SHOWN_SESSION, ["[data-forwards-marker]"]);
    await mouseClick(evaluate, marker);
    await until("the forwards' list", () => exists("[data-forwards-panel]"));
    const rows = await until("both forwards listed", () =>
      evaluate(`(() => {
        const row = (name) => document.querySelector("[data-forwards-panel] [data-forward-row=" + name + "]");
        return row("web") && row("proxy") && {
          web: row("web").textContent, webState: row("web").dataset.forwardState,
          proxy: row("proxy").textContent, proxyState: row("proxy").dataset.forwardState,
        };
      })()`),
    );
    if (
      rows.webState !== "listening" ||
      !rows.web.includes(
        `127.0.0.1:${FORWARD_PORT} reaches 127.0.0.1 port ${targetPort}`,
      )
    ) {
      fail(`the local forward is listed as ${JSON.stringify(rows.web)}`);
    }
    const proxyPort = Number(
      /SOCKS5 proxy on 127\.0\.0\.1:(\d+)/.exec(rows.proxy)?.[1] ?? 0,
    );
    if (rows.proxyState !== "listening" || !proxyPort) {
      fail(`the SOCKS proxy is listed as ${JSON.stringify(rows.proxy)}`);
    }
    await screenshot("port-forwards");
    const direct = await readFromPort(FORWARD_PORT);
    if (direct !== "forward-target-ok\n") {
      fail(`the local forward read ${JSON.stringify(direct)}`);
    }
    const proxied = await readThroughSocks(proxyPort, targetPort);
    if (proxied !== "forward-target-ok\n") {
      fail(`the SOCKS proxy read ${JSON.stringify(proxied)}`);
    }
    step(
      `a host's forwards were marked Forwarding 2 and listed with where they listen; both reached their target (SOCKS on ${proxyPort})`,
    );

    await mouseClick(evaluate, "[data-forwards-panel] [data-forward-stop=web]");
    await until("the local forward stopped", () =>
      exists(
        "[data-forwards-panel] [data-forward-row=web][data-forward-state=stopped]",
      ),
    );
    await until(
      "the Forwarding 1 marker",
      async () => (await text(marker)).trim() === "Forwarding 1",
    );
    await until("the local forward's port closed", () =>
      readFromPort(FORWARD_PORT).then(
        () => false,
        (error) => error.code === "ECONNREFUSED",
      ),
    );
    await pressKey(evaluate, "Escape");
    await until(
      "the forwards' list closed",
      async () => !(await exists("[data-forwards-panel]")),
    );
    await closeShown();
    if (await exists("[data-forwards-marker]")) {
      fail("a forwards marker stayed after its session closed");
    }
    await until("the SOCKS port closed with the session", () =>
      readFromPort(proxyPort).then(
        () => false,
        (error) => error.code === "ECONNREFUSED",
      ),
    );
    step("Stop closed one forward; closing the session closed the other");
    await forwardsWithoutTerminal({ forwarding, targetPort });
    await removeHost(forwarding);
  } finally {
    target.close();
  }

  // ---- The agent forwarding question (#26), for a host that asks for it.
  const agentFile = join(appData, "agent_forwarding.json");
  rmSync(agentFile, { force: true });
  const forwarded = shown("[data-agent-forwarded]");
  const agentHost = await labHost("agent-fwd", "agent_forwarding: true\n");
  const question = async () => {
    await doubleClick(agentHost.row);
    await until("the agent forwarding question", () =>
      exists(
        `${SHOWN_SESSION} [data-agent-question] [data-decision=withoutForwarding]:not(:disabled)`,
      ),
    );
  };
  await question();
  const where = await text(`${SHOWN_SESSION} [data-agent-question-where]`);
  if (where.trim() !== `127.0.0.1 port ${SSH_PORT}`) {
    fail(`the agent question names ${JSON.stringify(where)}`);
  }
  // Asked before the login: nothing of the device is on screen yet.
  if (
    (await status()) === "Connected" ||
    (await screen()).includes("test-ssh$")
  ) {
    fail("the agent question came after the session connected");
  }
  await reachable(
    evaluate,
    `${SHOWN_SESSION} [data-decision=forwardThisSession]`,
  );
  await screenshot("agent-question");
  await until("the safe answer focused", () =>
    evaluate(
      `document.activeElement?.dataset.decision === "withoutForwarding"`,
    ),
  );
  await pressKey(evaluate, "Escape");
  await connected();
  if (await exists(forwarded)) fail("Escape forwarded the agent");
  await type("agent\r");
  await until("the device sees no agent", async () =>
    (await screen()).includes("agent: not forwarded"),
  );
  step(
    "the agent question showed the address before connecting; Escape connected without forwarding",
  );
  await closeShown();

  await question();
  await mouseClick(
    evaluate,
    `${SHOWN_SESSION} [data-decision=forwardThisSession]`,
  );
  await connected();
  await until("the Agent forwarded marker", () => exists(forwarded));
  await type("agent\r");
  await until("the device reaches the agent", async () =>
    /agent keys: 1/.test(await screen()),
  );
  await type("drop\r");
  await until(
    "the lost connection",
    async () => (await status()) === "Closed: connection lost",
  );
  await type("\r");
  await until("the reconnect", async () => {
    if (await exists(`${SHOWN_SESSION} [data-agent-question]`)) {
      fail("the reconnect asked about the agent again");
    }
    return (
      (await status()) === "Connected" &&
      /reconnecting ---\s*test-ssh\$/.test(await screen())
    );
  });
  await until("the Agent forwarded marker after the reconnect", () =>
    exists(forwarded),
  );
  await checkHeaderLine(evaluate, SHOWN_SESSION, ["[data-agent-forwarded]"]);
  if (existsSync(agentFile)) fail("Forward for this session was written down");
  step(
    "Forward for this session forwarded the agent (marked), and a reconnect of the tab kept it without asking",
  );
  await closeShown();

  await question();
  await mouseClick(evaluate, `${SHOWN_SESSION} [data-decision=alwaysForward]`);
  await connected();
  await until("the Agent forwarded marker", () => exists(forwarded));
  const approved = await until(
    "the approval written",
    () => existsSync(agentFile) && readFileSync(agentFile, "utf8"),
  );
  if (
    !approved.includes("Lab/agent-fwd.yaml") ||
    !approved.includes(String(SSH_PORT))
  ) {
    fail(`agent_forwarding.json holds ${approved}`);
  }
  await closeShown();
  await doubleClick(agentHost.row);
  await until("the approved host connected", async () => {
    if (await exists(`${SHOWN_SESSION} [data-agent-question]`)) {
      fail("an approved host asked about the agent again");
    }
    return (await status()) === "Connected";
  });
  await until("the Agent forwarded marker", () => exists(forwarded));
  step(
    "Always forward to this host wrote agent_forwarding.json, and a new tab to it forwarded without asking",
  );

  // Taken back in Preferences (#211): listed with the host, its address
  // and a date; the open session keeps the agent, the next one asks.
  await openPreferences(evaluate);
  const approvalRow = `${PREFERENCES} [data-approval=agentForwarding]`;
  await until("the approval listed", () => exists(approvalRow));
  await mouseClick(evaluate, `${approvalRow} summary`);
  const listed = await text(approvalRow);
  if (
    !listed.includes("Lab/agent-fwd.yaml") ||
    !listed.includes(`127.0.0.1 port ${SSH_PORT}`) ||
    !/given /.test(listed)
  ) {
    fail(`the approval is listed as ${JSON.stringify(listed)}`);
  }
  await screenshot("approvals");
  // Changed while the list was out of sight (another window, a question
  // answered in a terminal): it is read again when shown.
  const sessionTab = `[data-tab-bar] [data-tab="${await evaluate(
    "window.smokeBeforePreferences",
  )}"]`;
  const keptAgents = readFileSync(agentFile, "utf8");
  for (const [what, change, expected] of [
    ["gone", () => rmSync(agentFile), false],
    ["back", () => writeFileSync(agentFile, keptAgents), true],
  ]) {
    await mouseClick(evaluate, sessionTab);
    await until("the Preferences tab out of sight", () =>
      evaluate(
        `!!document.querySelector(${JSON.stringify(PREFERENCES)})?.closest("[hidden]")`,
      ),
    );
    change();
    await openPreferences(evaluate);
    await until(
      `the approval ${what} once the list is shown again`,
      async () => (await exists(approvalRow)) === expected,
    );
  }
  await mouseClick(evaluate, `${PREFERENCES} [data-approvals-take-all]`);
  await until("the question before taking all back", async () =>
    (await text("[role=dialog] #dialog-title")).includes(
      "Take back every approval?",
    ),
  );
  await screenshot("approvals-take-all");
  await pressKey(evaluate, "Escape");
  await until(
    "the question closed",
    async () => !(await exists("[role=dialog] #dialog-title")),
  );
  if (!(await exists(approvalRow))) {
    fail("Escape took the approvals back all the same");
  }
  await mouseClick(evaluate, `${approvalRow} [data-approval-take-back]`);
  await until(
    "the approval gone from the list",
    async () => !(await exists(approvalRow)),
  );
  if (readFileSync(agentFile, "utf8").includes("agent-fwd")) {
    fail("the approval taken back is still in agent_forwarding.json");
  }
  await closePreferences(evaluate);
  if (!(await exists(forwarded))) {
    fail("taking the approval back ended the open session's forwarding");
  }
  await closeShown();
  await question();
  await pressKey(evaluate, "Escape");
  await connected();
  if (await exists(forwarded)) fail("a host taken back forwarded the agent");
  step(
    "Preferences listed the approval with its host and date, asked before taking all back, and once it was taken back a new tab to the host asked again",
  );
  await closeShown();
  await removeHost(agentHost);
  rmSync(agentFile, { force: true });

  // ---- X11 forwarding (#687). Without an X server the session opens and says
  // so; with one (a stand-in that lets every program in, at the display :0,
  // where the app looks on Windows) it asks first, and Stop ends it.
  const x11File = join(appData, "x11_forwarding.json");
  rmSync(x11File, { force: true });
  const x11Host = await labHost("x11-r1", "x11_forwarding: full\n");
  const x11Marker = shown("[data-x11-forwarded=full]");
  // The app looks for an X server there, also while none listens.
  const X11_PORT = 6000;
  connections.allow(X11_PORT);
  await doubleClick(x11Host.row);
  await connected();
  await until("why X11 is not forwarded", async () =>
    (await screen()).includes("X11 is not forwarded: no X server answers"),
  );
  if (await exists(x11Marker)) fail("X11 forwarded without an X server");
  await closeShown();
  const xServer = createTcpServer((socket) => {
    socket.on("error", () => {});
    socket.once("data", () =>
      socket.write(Buffer.from([1, 0, 11, 0, 0, 0, 0, 0])),
    );
  });
  await new Promise((resolve, reject) => {
    xServer.once("error", reject);
    xServer.listen(X11_PORT, "127.0.0.1", resolve);
  });
  try {
    await doubleClick(x11Host.row);
    await until("the X11 question", () =>
      exists(
        `${SHOWN_SESSION} [data-x11-question=full] [data-decision=withoutForwarding]:not(:disabled)`,
      ),
    );
    if (await exists(`${SHOWN_SESSION} [data-decision=alwaysForward]`)) {
      fail("full X11 forwarding can be allowed for good");
    }
    await reachable(
      evaluate,
      `${SHOWN_SESSION} [data-decision=forwardThisSession]`,
    );
    await screenshot("x11-question");
    await mouseClick(
      evaluate,
      `${SHOWN_SESSION} [data-decision=forwardThisSession]`,
    );
    await connected();
    await until("the X11 marker", () => exists(x11Marker));
    await checkHeaderLine(evaluate, SHOWN_SESSION, ["[data-x11-forwarded]"]);
    await screenshot("x11-forwarded");
    await mouseClick(evaluate, `${SHOWN_SESSION} [data-x11-stop]`);
    await until("the X11 marker gone", async () => !(await exists(x11Marker)));
    if ((await status()) !== "Connected") fail("Stop ended the session");
    if (existsSync(x11File)) fail("full X11 forwarding was written down");
  } finally {
    await new Promise((resolve) => xServer.close(resolve));
  }
  step(
    "X11 forwarding said that no X server answers, asked first with one, and Stop ended it with the session still open",
  );
  await closeShown();
  await removeHost(x11Host);

  // ---- A remote forward (#126): asked on this computer before the device
  // is asked to listen; once approved, a connection the device takes
  // (the test shell's `remote` command) reaches a service of the test's own.
  const remoteFile = join(appData, "remote_forwards.json");
  rmSync(remoteFile, { force: true });
  const service = createTcpServer((socket) => {
    socket.write("remote-target-ok\n");
    socket.pipe(socket);
  });
  await new Promise((resolve) => service.listen(0, "127.0.0.1", resolve));
  const servicePort = service.address().port;
  try {
    const remoteHost = await labHost(
      "rfwd-r1",
      `connect_timeout: 10\nforwards:\n  back: R 8022:${servicePort}\n`,
    );
    const remoteQuestion = async () => {
      await doubleClick(remoteHost.row);
      await until("the remote forward question", () =>
        exists(
          `${SHOWN_SESSION} [data-remote-question=back] [data-decision=doNotOpen]:not(:disabled)`,
        ),
      );
    };
    await remoteQuestion();
    const listen = await text(`${SHOWN_SESSION} [data-remote-question-listen]`);
    const reaches = await text(
      `${SHOWN_SESSION} [data-remote-question-target]`,
    );
    if (
      listen.trim() !== "127.0.0.1:8022" ||
      reaches.trim() !== `127.0.0.1:${servicePort}`
    ) {
      fail(
        `the remote forward question names ${JSON.stringify(listen)} and ${JSON.stringify(reaches)}`,
      );
    }
    if (
      (await status()) === "Connected" ||
      (await screen()).includes("test-ssh$")
    ) {
      fail("the remote forward question came after the session connected");
    }
    await reachable(
      evaluate,
      `${SHOWN_SESSION} [data-decision=openThisSession]`,
    );
    // The kept approval is this forward on this host, and says so (#350).
    const always = await text(`${SHOWN_SESSION} [data-decision=alwaysOpen]`);
    if (!/^Always open this forward on \S/.test(always.trim())) {
      fail(`the remote forward's always button says ${JSON.stringify(always)}`);
    }
    await screenshot("remote-forward-question");
    await until("the safe answer focused", () =>
      evaluate(`document.activeElement?.dataset.decision === "doNotOpen"`),
    );
    await pressKey(evaluate, "Escape");
    await connected();
    if (await exists(shown("[data-forwards-marker]"))) {
      fail("a declined remote forward was opened");
    }
    await type("remote 8022 hi\r");
    await until("the device has no forward", async () =>
      (await screen()).includes("remote: not forwarded"),
    );
    step(
      "the remote forward question showed where the device listens and what it reaches before connecting; Escape connected without it",
    );
    await closeShown();

    await remoteQuestion();
    await mouseClick(
      evaluate,
      `${SHOWN_SESSION} [data-decision=openThisSession]`,
    );
    await connected();
    const remoteMarker = shown("[data-forwards-marker]");
    await until(
      "the Forwarding 1 marker",
      async () =>
        (await exists(remoteMarker)) &&
        (await text(remoteMarker)).trim() === "Forwarding 1",
    );
    await mouseClick(evaluate, remoteMarker);
    const row = await until("the remote forward listed", () =>
      evaluate(
        `document.querySelector("[data-forwards-panel] [data-forward-row=back][data-forward-state=listening]")?.textContent ?? null`,
      ),
    );
    if (
      !row.includes(
        `The device's 127.0.0.1:8022 reaches 127.0.0.1 port ${servicePort}`,
      )
    ) {
      fail(`the remote forward is listed as ${JSON.stringify(row)}`);
    }
    await pressKey(evaluate, "Escape");
    // Escape closes the list but leaves the focus on the marker: give it
    // back to the terminal before typing.
    await evaluate(
      `document.querySelector(${JSON.stringify(`${SHOWN_SESSION} .terminal textarea`)}).focus()`,
    );
    await type("remote 8022 hello\r");
    await until("the device reached the service", async () =>
      (await screen()).includes("remote: remote-target-ok hello"),
    );
    if (existsSync(remoteFile)) {
      fail("Open for this session was written down");
    }
    step(
      "Open for this session opened the remote forward (Forwarding 1, listed as the device's); the device reached a service here through it",
    );

    // A device that does not answer the request (#528): the prompt is there
    // at once, and the forward says that it waits, then that it is not open.
    await type("remote silent\r");
    await until("the next remote forward left unanswered", async () =>
      (await screen()).includes("remote: silent"),
    );
    await closeShown();
    await remoteQuestion();
    await mouseClick(
      evaluate,
      `${SHOWN_SESSION} [data-decision=openThisSession]`,
    );
    await connected();
    await until(
      "the Forwards waiting marker",
      async () =>
        (await exists(remoteMarker)) &&
        (await text(remoteMarker)).trim() === "Forwards waiting",
    );
    await mouseClick(evaluate, remoteMarker);
    const silentRow = (state) =>
      evaluate(
        `document.querySelector("[data-forwards-panel] [data-forward-row=back][data-forward-state=${state}]")?.textContent ?? null`,
      );
    const waits = await until("the remote forward listed as waiting", () =>
      silentRow("waiting"),
    );
    if (!waits.includes("Waiting for the device to answer")) {
      fail(`the waiting remote forward is listed as ${JSON.stringify(waits)}`);
    }
    await screenshot("remote-forward-waiting");
    const unanswered = await until("the remote forward given up", () =>
      silentRow("failed"),
    );
    if (
      !unanswered.includes("no answer within") ||
      (await text(remoteMarker)).trim() !== "Forwards not open"
    ) {
      fail(
        `the unanswered remote forward is listed as ${JSON.stringify(unanswered)}`,
      );
    }
    await pressKey(evaluate, "Escape");
    step(
      "a remote forward the device did not answer left the prompt at once, said that it waits, then that it is not open",
    );
    await closeShown();
    await removeHost(remoteHost);
  } finally {
    service.close();
    rmSync(remoteFile, { force: true });
  }

  // ---- Automatic reconnect (#24): the closed bar counts down and tries.
  const autoHost = await labHost("auto-r1", "auto_reconnect: true\n");
  await doubleClick(autoHost.row);
  await connected();
  const countdown = shown("[data-auto-reconnect]");
  await type("drop\r");
  const first = await until("the countdown", async () =>
    (await exists(countdown)) ? text(countdown) : null,
  );
  if (!/Reconnecting in \d+ s \(try 1 of \d+\)/.test(first)) {
    fail(`the countdown reads ${JSON.stringify(first)}`);
  }
  await screenshot("auto-reconnect");
  await until(
    "the session reconnected by itself",
    async () =>
      (await status()) === "Connected" &&
      /reconnecting ---\s*test-ssh\$/.test(await screen()),
  );
  step(
    `a lost connection counted down ("${first.trim().replace(/\s+/g, " ")}") and reconnected by itself`,
  );

  await type("drop\r");
  const second = await until("the second countdown", async () =>
    (await exists(countdown)) ? text(countdown) : null,
  );
  if (!/try 2 of/.test(second)) fail(`the second countdown reads ${second}`);
  await type("x");
  await until("the countdown stopped", async () => !(await exists(countdown)));
  // Longer than that wait (4 s): it stays closed.
  await sleep(6000);
  if (!(await status()).startsWith("Closed")) {
    fail(`the stopped countdown reconnected all the same: ${await status()}`);
  }
  await type("\r");
  await until(
    "the session reconnected with Enter",
    async () => (await status()) === "Connected",
  );
  step("a key stopped the countdown, and Enter reconnected");

  // ---- Key bindings (#24), with the session connected for a snippet key.
  const snippetsFile = join(workspace, "_snippets.yaml");
  if (existsSync(snippetsFile)) fail("a snippets file was there already");
  writeFileSync(snippetsFile, "Key check: later 0 snippet-key-ok\n");
  const sessionTerminal = await evaluate(
    `document.querySelector("${SHOWN_SESSION}").dataset.tab`,
  );
  const themeOf = () =>
    evaluate(
      `document.querySelector('.slot[data-tab="${sessionTerminal}"] .terminal').xterm.options.theme.background`,
    );
  const backgroundBefore = await themeOf();
  await openPreferences(evaluate);
  const bindings = `${PREFERENCES} [data-key-bindings]`;
  const field = (action) => `${bindings} [name=preference-key-${action}]`;
  const valueOf = (selector) =>
    evaluate(`document.querySelector(${JSON.stringify(selector)}).value`);
  await until("the key bindings", () => exists(field("quick-open")));
  if ((await valueOf(field("quick-open"))) !== "Ctrl+K") {
    fail(`Quick open is bound to ${await valueOf(field("quick-open"))}`);
  }
  await mouseClick(evaluate, field("quick-open"));
  await pressKey(evaluate, "j", "KeyJ", CTRL | ALT);
  await until(
    "Quick open moved to Ctrl+Alt+J",
    async () => (await valueOf(field("quick-open"))) === "Ctrl+Alt+J",
  );
  // A key the app keeps is refused, with its reason.
  await mouseClick(evaluate, field("details"));
  await pressKey(evaluate, "F", "KeyF", CTRL | SHIFT);
  await until("the refusal", async () =>
    (await text(`${bindings} [data-key-refused]`)).includes(
      "Ctrl+Shift+F is kept by the app: it searches the scrollback.",
    ),
  );
  if ((await valueOf(field("details"))) !== "Ctrl+Shift+D") {
    fail(`a refused key was recorded: ${await valueOf(field("details"))}`);
  }
  await screenshot("key-bindings");
  // A snippet on a key of its own.
  const snippetKey = `${bindings} [name=preference-new-snippet-key]`;
  await mouseClick(evaluate, snippetKey);
  await pressKey(evaluate, "y", "KeyY", CTRL | ALT);
  await until(
    "the snippet's key recorded",
    async () => (await valueOf(snippetKey)) === "Ctrl+Alt+Y",
  );
  await until("the snippet offered for a key", () =>
    exists(
      `${bindings} [name=preference-new-snippet-key-snippet] option[value="Key check"]`,
    ),
  );
  await evaluate(`(() => {
    const select = document.querySelector(${JSON.stringify(`${bindings} [name=preference-new-snippet-key-snippet]`)});
    select.value = "Key check";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await clickButton(evaluate, "Add", bindings);
  await until("the snippet key listed", async () =>
    (await text(`${bindings} .chord`)).includes("Ctrl+Alt+Y"),
  );
  // Out of the fields: the moved key opens the palette, the old one not.
  await mouseClick(evaluate, `${PREFERENCES} h2`);
  await pressKey(evaluate, "j", "KeyJ", CTRL | ALT);
  await until("the palette by Ctrl+Alt+J", () =>
    exists("input[name=palette-query]"),
  );
  await pressKey(evaluate, "Escape");
  await until(
    "the palette closed",
    async () => !(await exists("input[name=palette-query]")),
  );
  await mouseClick(evaluate, `${PREFERENCES} h2`);
  await pressKey(evaluate, "k", "KeyK", CTRL);
  await sleep(1000);
  if (await exists("input[name=palette-query]")) {
    fail("Ctrl+K still opens the palette after Quick open moved");
  }
  step(
    "a shortcut moved to Ctrl+Alt+J works there and no longer on Ctrl+K; a key the app keeps was refused with its reason",
  );

  // ---- Colour schemes (#24): the terminal takes the scheme's colours.
  const scheme = `${PREFERENCES} [name=preference-color-scheme]`;
  const chooseScheme = (id) =>
    evaluate(`(() => {
      const select = document.querySelector(${JSON.stringify(scheme)});
      select.value = ${JSON.stringify(id)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
  await chooseScheme("dracula");
  const dracula = await until("the Dracula background", async () => {
    const now = await themeOf();
    return now !== backgroundBefore && now;
  });
  if (dracula.toLowerCase() !== "#282a36") {
    fail(`the Dracula scheme's background is ${dracula}`);
  }
  await screenshot("colour-scheme");
  step(
    `the Dracula scheme gave the terminal its colours (${backgroundBefore} → ${dracula})`,
  );

  // The snippet key sends its snippet once to the connected session.
  await closePreferences(evaluate);
  await evaluate(
    `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
  );
  await until("the session's terminal has the keys", () =>
    evaluate(`!!document.activeElement?.closest("${SHOWN_SESSION}")`),
  );
  // The command line typed by the key, and its output (which the shell
  // prints after its next prompt), each counted.
  const snippetSends = async () => {
    const shownNow = await screen();
    return {
      typed: shownNow.split("later 0 snippet-key-ok").length - 1,
      output: [...shownNow.matchAll(/(?<!later 0 )snippet-key-ok/g)].length,
    };
  };
  await pressKey(evaluate, "y", "KeyY", CTRL | ALT);
  await until(
    "the snippet's output",
    async () => (await snippetSends()).output >= 1,
  );
  await sleep(1500);
  const sends = await snippetSends();
  if (sends.typed !== 1 || sends.output !== 1) {
    fail(`the snippet key sent its snippet ${JSON.stringify(sends)}`);
  }
  step(
    "a key bound to a one-line snippet sent it once to the connected session",
  );

  // ---- The keymap (#101): F5 mapped to a line with its Enter reaches the
  // device once (as a paste since #341: a lab host and the default
  // preferences ask nothing); a
  // key the app keeps is refused in the editor; "send the next key as it
  // is" makes Ctrl+V reach the device as 0x16 instead of pasting.
  await openPreferences(evaluate);
  const mapKey = `${bindings} [name=preference-new-keymap-key]`;
  await mouseClick(evaluate, mapKey);
  await pressKey(evaluate, "V", "KeyV", CTRL);
  await until("Ctrl+V refused in the keymap", async () =>
    (await text(`${bindings} [data-key-refused]`)).includes(
      "Ctrl+V is kept by the app: it pastes.",
    ),
  );
  if ((await valueOf(mapKey)) !== "") {
    fail(`a refused key was recorded: ${await valueOf(mapKey)}`);
  }
  await pressKey(evaluate, "F5", "F5");
  await until("F5 recorded", async () => (await valueOf(mapKey)) === "F5");
  await evaluate(`(() => {
    const input = document.querySelector(${JSON.stringify(`${bindings} [name=preference-new-keymap-text]`)});
    // The escape as typed (backslash r): a single-line field drops a real CR.
    input.value = "later 0 keymap-f5-ok\\\\r";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await mouseClick(evaluate, `${bindings} [data-keymap-add]`);
  await until("the F5 mapping listed", () =>
    exists(`${bindings} [data-keymap-row="F5"]`),
  );
  await screenshot("keymap");
  await closePreferences(evaluate);
  await evaluate(
    `document.querySelector("${SHOWN_SESSION} .xterm textarea")?.focus()`,
  );
  await until("the session's terminal has the keys", () =>
    evaluate(`!!document.activeElement?.closest("${SHOWN_SESSION}")`),
  );
  const mapSends = async () => {
    const shownNow = await screen();
    return {
      typed: shownNow.split("later 0 keymap-f5-ok").length - 1,
      output: [...shownNow.matchAll(/(?<!later 0 )keymap-f5-ok/g)].length,
    };
  };
  await pressKey(evaluate, "F5", "F5");
  await until(
    "the mapped string's output",
    async () => (await mapSends()).output >= 1,
  );
  await sleep(1500);
  const mapped = await mapSends();
  if (mapped.typed !== 1 || mapped.output !== 1) {
    fail(`F5 sent its string ${JSON.stringify(mapped)}`);
  }
  step("F5 mapped to a line sent it once to the connected session");

  // Send the next key as it is: Ctrl+V is 0x16 (the keys command shows each
  // chunk the device receives in hex).
  await type("keys\r");
  await until("the keys command running", async () =>
    /keys\s*$/.test((await screen()).trimEnd()),
  );
  const keyLines = async () => (await screen()).match(/key [0-9a-f]+/g) ?? [];
  const keysBefore = (await keyLines()).length;
  await pressKey(evaluate, "Q", "KeyQ", CTRL | SHIFT);
  await until("the hint that the next key goes as it is", () =>
    exists("[data-next-key-hint]"),
  );
  await pressKey(evaluate, "V", "KeyV", CTRL);
  await until("Ctrl+V reached the device as 0x16", async () => {
    const lines = await keyLines();
    return lines.length > keysBefore && lines.at(-1) === "key 16";
  });
  await until(
    "the hint gone after the key",
    async () => !(await exists("[data-next-key-hint]")),
  );
  await type("q");
  await until("the prompt after keys", async () =>
    /q\s*test-ssh\$/.test(await screen()),
  );
  step("send the next key as it is sent Ctrl+V to the device as 0x16");

  await openPreferences(evaluate);
  await mouseClickElement(
    evaluate,
    `document.querySelector(${JSON.stringify(`${bindings} [data-keymap-row="F5"] button`)})`,
    "the F5 mapping's Remove",
  );
  await until(
    "the F5 mapping removed",
    async () => !(await exists(`${bindings} [data-keymap-row="F5"]`)),
  );
  await closePreferences(evaluate);

  // Everything back as it was, for the parts after this one.
  await openPreferences(evaluate);
  await chooseScheme("default");
  await until(
    "the default colours again",
    async () => (await themeOf()) === backgroundBefore,
  );
  await mouseClickElement(
    evaluate,
    `document.querySelector(${JSON.stringify(field("quick-open"))}).parentElement.querySelector("button")`,
    "Quick open's Reset",
  );
  await until(
    "Quick open back on Ctrl+K",
    async () => (await valueOf(field("quick-open"))) === "Ctrl+K",
  );
  await clickButton(evaluate, "Remove", bindings);
  await until(
    "the snippet key removed",
    async () => !(await exists(`${bindings} .chord`)),
  );
  await closePreferences(evaluate);
  rmSync(snippetsFile);
  await closeShown();
  await removeHost(autoHost);

  // ---- The system's ssh client (#26) for a device that offers only
  // algorithms the app lacks: the stand-in sends its offer, and to the
  // system's client an RSA host key with nothing valid after it, so the
  // client never logs in. The tab, its marker and the host-key card the
  // app shows before the client may connect (#129) are checked; Cancel
  // keeps the client from connecting, and the tab says why.
  const ancient = join(workspace, "Lab", "ancient-sw.yaml");
  writeFileSync(
    ancient,
    `name: ancient-sw\naddress: 127.0.0.1\nport: ${UNSUPPORTED_PORT}\ncredential_profile: agent-login\n`,
  );
  const ancientRow = 'nav [data-host="Lab/ancient-sw.yaml"]';
  await until("ancient-sw in the tree", () => exists(ancientRow));
  await doubleClick(ancientRow);
  const card = shown("[data-negotiation-failure=unsupported]");
  await until("the unsupported failure", () =>
    exists(`${card} [data-system-ssh]`),
  );
  if (!(await text(card)).includes("Legacy crypto would not help")) {
    fail(`the failure card says ${await text(card)}`);
  }
  if (
    (await text(`${card} [data-system-ssh]`)).trim() !==
    "Open with the system ssh (insecure)"
  ) {
    fail(`the button reads ${await text(`${card} [data-system-ssh]`)}`);
  }
  await screenshot("system-ssh-offer");
  // What the device offers, copied for a report (#130): its SSH version and
  // its algorithms, and neither the host's name nor its address.
  const version = (await text(`${card} [data-ssh-version]`)).trim();
  if (version !== "SSH-2.0-OldDevice_1.0")
    fail(`the failure card shows the SSH version "${version}"`);
  const savedClipboard = readClipboard();
  try {
    await mouseClick(evaluate, `${card} [data-copy-offer]`);
    await until(
      "Copied on the button",
      async () => (await text(`${card} [data-copy-offer]`)).trim() === "Copied",
    );
    const copied = readClipboard().replaceAll("\r\n", "\n");
    const lines = copied.split("\n");
    for (const line of [
      `SSH version: ${version}`,
      "Nothing in common for: key-exchange",
      "Legacy crypto: off",
      "MAC offered: hmac-md5, hmac-md5-96",
    ]) {
      if (!lines.includes(line))
        fail(`the copied offer lacks "${line}": ${JSON.stringify(copied)}`);
    }
    if (/ancient-sw|127\.0\.0\.1/.test(copied))
      fail(`the copied offer names the host: ${JSON.stringify(copied)}`);
  } finally {
    writeClipboard(savedClipboard);
  }
  step(
    "the failure card showed the device's SSH version, and Copy copied what it offers without its name or address",
  );
  if (systemSshOnPath()) {
    await mouseClick(evaluate, `${card} [data-system-ssh]`);
    // The tab opens at once: its session asks the client what it supports
    // (`ssh -Q`, up to 30 s each the first time in a run, #408) and says so
    // meanwhile (#413), so the tab no longer waits for the answer.
    await until(
      "the system ssh tab",
      async () =>
        (await exists(shown("[data-session-protocol=local]"))) ||
        Promise.reject(
          new Error(
            `the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
          ),
        ),
      10_000,
    );
    await until(
      "the Insecure marker",
      async () => (await text(shown("[data-insecure]"))).trim() === "Insecure",
    );
    await checkHeaderLine(evaluate, SHOWN_SESSION, ["[data-insecure]"]);
    if (await exists("[data-negotiation-failure]")) {
      fail(
        "the system ssh opened beside the failed tab instead of in its place",
      );
    }
    // The app has no key for the stand-in: the client fetched it, and the
    // card asks about it over the tab. Only with a client that runs: the
    // one lent to Windows Sandbox exits at once with 0xC0000135, a DLL not
    // found (#265), so it fetches no key and the tab ends with the client's
    // exit status.
    if (systemSshRuns()) {
      const systemCard = shown("[data-host-key=first-use]");
      // The client is asked what it supports first (up to 30 s a query the
      // first time in a run, #408), then fetches the key (up to 15 s).
      await until(
        "the stand-in's host key asked about in the system ssh tab",
        async () =>
          (await exists(
            `${systemCard} [data-decision=cancel]:not(:disabled)`,
          )) ||
          Promise.reject(
            new Error(
              `the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
            ),
          ),
        75_000,
      );
      // The wait for the client's answer is over: the tab no longer says
      // it is asking (#413).
      if (await exists(shown("[data-session-waiting]"))) {
        fail(
          `the system ssh tab still says ${JSON.stringify(await status())} while it asks about the key`,
        );
      }
      const asked = await text(systemCard);
      if (!asked.includes("ssh-rsa") || !asked.includes("SHA256:")) {
        fail(
          `the system ssh host-key card lacks the type or fingerprint: ${asked}`,
        );
      }
      await screenshot("system-ssh");
      await mouseClick(evaluate, `${systemCard} [data-decision=cancel]`);
      await until(
        "the refused key said in the system ssh tab",
        async () =>
          `${await status()} ${await text(".centre")}`.includes(
            "host key was not trusted",
          ) ||
          Promise.reject(
            new Error(`the status says ${JSON.stringify(await status())}`),
          ),
      );
      if (await exists("[data-host-key]")) {
        fail("the host-key card stayed after Cancel");
      }
      await screenshot("system-ssh-not-trusted");
      step(
        "Open with the system ssh (insecure) replaced the failed tab with a local one marked Insecure, asked about the device's key first, and Cancel kept the client from connecting",
      );
    } else {
      await screenshot("system-ssh");
      step(
        "Open with the system ssh (insecure) replaced the failed tab with a local one marked Insecure",
      );
      console.log(
        "SKIPPED: the ssh client on the PATH does not run here (ssh -V fails), so its host-key card is not checked",
      );
    }
    await leaveShown();
  } else {
    console.log(
      "SKIPPED: no ssh client on the PATH, so the steps that open the system ssh are not run",
    );
    // The failed tab is closed already: the card's own New connection.
    await clickButton(evaluate, "New connection", card);
    await until("the connect view", () => exists(".slot.connect"));
  }
  rmSync(ancient);
  await until(
    "ancient-sw gone from the tree",
    async () => !(await exists(ancientRow)),
  );

  // ---- The same stand-in behind a jump host (#129): no longer refused.
  // The app connects the jump host (the test server, with the agent
  // profile) itself and tunnels the client to the device through it; the
  // stand-in's key is asked about through the tunnel, and Cancel keeps the
  // client from connecting.
  const ancientBastion = await labHost("ancient-bastion");
  const behind = join(workspace, "Lab", "ancient-behind.yaml");
  writeFileSync(
    behind,
    `name: ancient-behind\naddress: 127.0.0.1\nport: ${UNSUPPORTED_PORT}\ncredential_profile: agent-login\njump_host: Lab/ancient-bastion.yaml\n`,
  );
  const behindRow = 'nav [data-host="Lab/ancient-behind.yaml"]';
  await until("ancient-behind in the tree", () => exists(behindRow));
  await doubleClick(behindRow);
  await until(
    "the unsupported failure behind the jump host",
    async () =>
      (await exists(`${card} [data-system-ssh]`)) ||
      Promise.reject(
        new Error(
          `the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
        ),
      ),
    30_000,
  );
  if (systemSshOnPath()) {
    await mouseClick(evaluate, `${card} [data-system-ssh]`);
    await until(
      "the system ssh tab behind the jump host",
      async () =>
        (await exists(shown("[data-session-protocol=local]"))) ||
        Promise.reject(
          new Error(
            `the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
          ),
        ),
      45_000,
    );
    await until(
      "the Insecure marker behind the jump host",
      async () => (await text(shown("[data-insecure]"))).trim() === "Insecure",
    );
    // The header names the jump host once the host's settings are read
    // (as for an SSH tab); it needs no working client.
    await until(
      "the system ssh tab saying it goes through ancient-bastion",
      () =>
        exists(shown('[data-session-jump-host="Lab/ancient-bastion.yaml"]')),
    ).catch(async (error) =>
      fail(
        `${error.message}: the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
      ),
    );
    if (systemSshRuns()) {
      const behindCard = shown("[data-host-key=first-use]");
      await until(
        "the stand-in's host key asked about through the jump host",
        async () =>
          (await exists(
            `${behindCard} [data-decision=cancel]:not(:disabled)`,
          )) ||
          Promise.reject(
            new Error(
              `the pane shows ${JSON.stringify((await text(".centre")).slice(0, 300))}`,
            ),
          ),
        30_000,
      );
      const asked = await text(behindCard);
      if (!asked.includes("ssh-rsa") || !asked.includes("SHA256:")) {
        fail(
          `the host-key card behind the jump host lacks the type or fingerprint: ${asked}`,
        );
      }
      await screenshot("system-ssh-jump-host");
      await mouseClick(evaluate, `${behindCard} [data-decision=cancel]`);
      await until(
        "the refused key said in the system ssh tab behind the jump host",
        async () =>
          `${await status()} ${await text(".centre")}`.includes(
            "host key was not trusted",
          ) ||
          Promise.reject(
            new Error(`the status says ${JSON.stringify(await status())}`),
          ),
      );
      step(
        "a host behind a jump host opened with the system ssh: the app went through the jump host, the tab said so and was marked Insecure, the device's key was asked about through the tunnel, and Cancel kept the client from connecting",
      );
    } else {
      await screenshot("system-ssh-jump-host");
      step(
        "a host behind a jump host opened with the system ssh, marked Insecure and saying it goes through the jump host",
      );
      console.log(
        "SKIPPED: the ssh client on the PATH does not run here (ssh -V fails), so the key fetched through the jump host is not checked",
      );
    }
    await leaveShown();
  } else {
    console.log(
      "SKIPPED: no ssh client on the PATH, so the system ssh is not opened through a jump host",
    );
    await clickButton(evaluate, "New connection", card);
    await until("the connect view", () => exists(".slot.connect"));
  }
  rmSync(behind);
  await until(
    "ancient-behind gone from the tree",
    async () => !(await exists(behindRow)),
  );
  await removeHost(ancientBastion);

  // ---- A group exchange whose group is too small (#83): the card names
  // the size the device sent, and offers the system's ssh client.
  const smallGroup = join(workspace, "Lab", "small-group-sw.yaml");
  writeFileSync(
    smallGroup,
    `name: small-group-sw\naddress: 127.0.0.1\nport: ${SMALL_GROUP_PORT}\nlegacy_crypto: true\ncredential_profile: agent-login\n`,
  );
  const smallGroupRow = 'nav [data-host="Lab/small-group-sw.yaml"]';
  await until("small-group-sw in the tree", () => exists(smallGroupRow));
  await doubleClick(smallGroupRow);
  const groupCard = shown("[data-negotiation-failure=unsupported]");
  await until("the refused group", () =>
    exists(`${groupCard} [data-refused-group="1024"]`),
  );
  const groupText = await text(groupCard);
  for (const expected of [
    "The device sent a 1024-bit key-exchange group",
    "Even with legacy crypto on, groups smaller than 2048 bits are refused",
  ]) {
    if (!groupText.includes(expected)) {
      fail(`the refused-group card does not say "${expected}": ${groupText}`);
    }
  }
  if (!(await exists(`${groupCard} [data-system-ssh]`))) {
    fail("the refused-group card does not offer the system ssh");
  }
  await screenshot("refused-group");
  step(
    "a 1024-bit key-exchange group was refused, named on the card with the system ssh offered",
  );
  // The session is closed already: the card's own New connection.
  await clickButton(evaluate, "New connection", groupCard);
  await until("the connect view", () => exists(".slot.connect"));
  rmSync(smallGroup);
  await until(
    "small-group-sw gone from the tree",
    async () => !(await exists(smallGroupRow)),
  );
}
