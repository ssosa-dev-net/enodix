// Drives the installed app's update notice over WebView2's DevTools port,
// for the update-path check (#88); run by scripts/sandbox-installer.ps1
// with the mapped Node. It prints one JSON line and exits 0, or prints why
// not and exits 1.
//
//   node update-path-drive.mjs notice <port>    wait for the update notice;
//        prints { version, install }
//   node update-path-drive.mjs install <port>   click "Install and restart";
//        prints { error } with the text the window shows, or { error: null }
//        if none showed within 60 s (the installer has taken over)

const [command, port] = process.argv.slice(2);

/** Where the driver is, for the heartbeat and the watchdog. */
let stage = "starting";
const HARD_LIMIT_S = 120;

// Any way out is logged with its reason; a failure also runs the dump.
let dumped = false;
async function failWith(reason, error) {
  log(`${reason}: ${error?.stack ?? error ?? ""}`);
  if (!dumped) {
    dumped = true;
    await Promise.race([dump(), new Promise((r) => setTimeout(r, 20_000))]);
  }
  process.exit(1);
}
process.on("uncaughtException", (error) =>
  failWith("uncaught exception", error),
);
process.on("unhandledRejection", (error) =>
  failWith("unhandled rejection", error),
);
process.on("exit", (code) => log(`exit with code ${code} at: ${stage}`));
// Every 5 s, so that a log which goes quiet means a frozen process.
setInterval(() => log(`still at: ${stage}`), 5000).unref();
// The driver ends itself, saying where, before the check's own deadline.
setTimeout(
  () => failWith(`hard limit of ${HARD_LIMIT_S} s reached at: ${stage}`),
  HARD_LIMIT_S * 1000,
).unref();

/** One line on stderr, which the check's log keeps: where a failure stopped. */
function log(text) {
  console.error(
    `[drive ${command} ${new Date().toISOString().slice(11, 19)}] ${text}`,
  );
}

/** Rejects if `promise` is not settled within `ms`, naming `what`. */
function within(ms, what, promise) {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(
      () => reject(new Error(`${what}: no answer within ${ms / 1000} s`)),
      ms,
    );
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
}

async function pageTargets() {
  const answer = await fetch(`http://127.0.0.1:${port}/json`, {
    signal: AbortSignal.timeout(10_000),
  });
  return (await answer.json()).filter((target) => target.type === "page");
}

async function connect(target) {
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await within(
    10_000,
    "the DevTools connection",
    new Promise((resolve, reject) => {
      socket.addEventListener("open", resolve);
      socket.addEventListener("error", () =>
        reject(new Error("the DevTools connection failed")),
      );
    }),
  );
  let next = 0;
  const waiting = new Map();
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    waiting.get(message.id)?.(message);
    waiting.delete(message.id);
  });
  const evaluate = async (expression, awaitPromise = false) => {
    const id = ++next;
    const answer = within(
      15_000,
      "Runtime.evaluate",
      new Promise((resolve) => waiting.set(id, resolve)),
    );
    socket.send(
      JSON.stringify({
        id,
        method: "Runtime.evaluate",
        params: { expression, returnByValue: true, awaitPromise },
      }),
    );
    const message = await answer;
    if (message.result?.exceptionDetails) {
      throw new Error(
        `the page threw: ${message.result.exceptionDetails.exception?.description ?? message.result.exceptionDetails.text}`,
      );
    }
    return message.result?.result?.value;
  };
  evaluate.close = () => socket.close();
  return evaluate;
}

/** What the page shows and what the app says of the update, when the
 * driver gives up: its visible text, the elements looked for, and the
 * outcome of a fresh check as the app's own commands give it. */
async function dump() {
  try {
    for (const target of await pageTargets()) {
      const evaluate = await connect(target);
      stage = "dumping the page";
      const text = await evaluate(
        `JSON.stringify({
          text: document.body.innerText.slice(0, 1500),
          notice: !!document.querySelector("[data-update]"),
          status: document.querySelector("[data-update-status]")?.dataset.updateStatus ?? null,
          error: document.querySelector("[data-update-error]")?.textContent ?? null,
        })`,
      );
      log(`the page: ${text}`);
      stage = "asking the app for a fresh check";
      const checked = await evaluate(
        `(async () => {
          const call = (name) => window.__TAURI_INTERNALS__.invoke(name).then(JSON.stringify, (e) => "error: " + e);
          return JSON.stringify({ build: await call("update_build"), check: await call("update_check_now") });
        })()`,
        true,
      );
      log(`update_build and update_check_now: ${checked}`);
      evaluate.close();
    }
  } catch (error) {
    log(`the dump failed: ${error.message}`);
  }
}

/** Evaluates `expression` on the app's page until it gives something. */
async function until(what, expression, seconds, dumpOnGiveUp = true) {
  const deadline = Date.now() + seconds * 1000;
  let last = "no page";
  let lastSeen = "";
  let lastLogged = "";
  log(`waiting for ${what} (up to ${seconds} s)`);
  while (Date.now() < deadline) {
    try {
      const targets = await pageTargets();
      if (targets.length === 0) last = "the port is open but lists no page";
      for (const target of targets) {
        const seen = `${target.title} ${target.url}`;
        if (seen !== lastSeen) log(`page: ${seen}`);
        lastSeen = seen;
        stage = `${what}: connecting to ${seen}`;
        const evaluate = await connect(target);
        stage = `${what}: evaluating on ${seen}`;
        const value = await evaluate(expression).finally(evaluate.close);
        if (value) return value;
        last = `no match on ${seen}`;
      }
    } catch (error) {
      last = error.message;
    }
    if (last !== lastLogged) log(`${what}: ${last}`);
    lastLogged = last;
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
  if (dumpOnGiveUp) {
    dumped = true;
    await dump();
  }
  throw new Error(`${what}: not within ${seconds} s (${last})`);
}

const notice = `(() => {
  const notice = document.querySelector("[data-update]");
  return notice && {
    action: notice.dataset.update,
    version: notice.dataset.updateVersion,
    install: !!notice.querySelector("[data-update-install]"),
  };
})()`;

try {
  if (command === "notice") {
    console.log(JSON.stringify(await until("the update notice", notice, 90)));
  } else if (command === "install") {
    await until(
      "the install button",
      `(() => { const b = document.querySelector("[data-update-install]"); if (!b) return false; b.click(); return true; })()`,
      30,
    );
    let error = null;
    try {
      error = await until(
        "an error",
        `document.querySelector("[data-update-error]")?.textContent?.trim() || false`,
        60,
        false,
      );
    } catch {
      // The window went away or showed nothing: the installer has taken over.
    }
    console.log(JSON.stringify({ error }));
  } else {
    console.error(`unknown command ${command}`);
    process.exit(2);
  }
} catch (error) {
  console.error(error.message);
  process.exit(1);
}
