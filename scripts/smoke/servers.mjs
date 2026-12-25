// Areas of the end-to-end smoke test (scripts/smoke.mjs). The temporary TFTP, SFTP and FTP servers.

import { createSocket } from "node:dgram";
import { mkdirSync, writeFileSync } from "node:fs";
import { connect as tcpConnect } from "node:net";
import { join } from "node:path";
import {
  CTRL,
  checkContrast,
  connections,
  fail,
  mouseClick,
  paletteChoose,
  pressKey,
  until,
  userData,
} from "./helpers.mjs";

// Where the temporary TFTP server listens (#137), on 127.0.0.1 (UDP): apart
// from the run of TCP ports above, which other branches extend (22731, #133).
const TFTP_PORT = 22740;

// Where the temporary SFTP server listens (#137), on 127.0.0.1 (TCP).
const SFTP_PORT = 22750;

// Where the temporary FTP server listens (#137), on 127.0.0.1 (TCP). Its
// passive transfers use the ports it always does (28021-28036).
const FTP_PORT = 22760;

/**
 * Fetches `file` from the TFTP server on 127.0.0.1:`port` as a device
 * does (RFC 1350, 512-byte blocks): `{ data }`, `{ error, message }`, or
 * `{ noReply: true }` when nothing answers within `wait` ms.
 */
function tftpGet(port, file, wait = 3000) {
  return new Promise((resolve) => {
    const socket = createSocket("udp4");
    const chunks = [];
    let settled = false;
    let timer = null;
    const done = (value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      // Closed a moment later: the last acknowledgement goes out first.
      setTimeout(() => socket.close(), 500);
      resolve(value);
    };
    const waitFor = () => {
      clearTimeout(timer);
      timer = setTimeout(() => done({ noReply: true }), wait);
    };
    socket.on("message", (message, from) => {
      const opcode = message.readUInt16BE(0);
      if (opcode === 5) {
        done({
          error: message.readUInt16BE(2),
          message: message.subarray(4, message.length - 1).toString(),
        });
        return;
      }
      if (opcode !== 3) {
        done({ error: -1, message: `opcode ${opcode}` });
        return;
      }
      const block = message.readUInt16BE(2);
      chunks[block - 1] = message.subarray(4);
      socket.send(
        Buffer.from([0, 4, message[2], message[3]]),
        from.port,
        from.address,
      );
      if (message.length - 4 < 512)
        done({ data: Buffer.concat(chunks).toString() });
      else waitFor();
    });
    const request = Buffer.concat([
      Buffer.from([0, 1]),
      Buffer.from(file),
      Buffer.from([0]),
      Buffer.from("octet"),
      Buffer.from([0]),
    ]);
    waitFor();
    socket.send(request, port, "127.0.0.1");
  });
}

/**
 * The temporary TFTP server (#137): the palette opens its panel, which
 * starts read only and for the open sessions' devices by default. Started
 * on 127.0.0.1 answering any address (the test is its own device), it
 * shows in the status line; a device fetches a file, a name outside the
 * folder is refused, both in the panel's log; Stop in the status line
 * closes the port.
 */
export async function tftpServer({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const SMOKE_CONFIG = "hostname smoke\n";
  const folder = join(userData, "tftp");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "smoke.cfg"), SMOKE_CONFIG);

  await pressKey(evaluate, "k", "KeyK", CTRL);
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(evaluate, "tftp", '[data-palette-command="tftp-server"]');
  await until("the TFTP panel's form", () =>
    exists("[data-dialog=tftp] [data-tftp-form]"),
  );
  await until("the TFTP panel's addresses", () =>
    evaluate(
      `document.querySelectorAll("[name=tftp-address] option").length > 0`,
    ),
  );
  const defaults = await evaluate(`(() => {
    const ticked = (name) => document.querySelector("[name=" + name + "]").checked;
    return {
      any: ticked("tftp-any-address"),
      write: ticked("tftp-allow-write"),
      minutes: document.querySelector("[name=tftp-minutes]").value,
      also: document.querySelector("[name=tftp-also]")?.value ?? null,
    };
  })()`);
  // Limited to the open sessions, it offers addresses to type (#352).
  if (
    defaults.any ||
    defaults.write ||
    defaults.minutes !== "30" ||
    defaults.also !== ""
  )
    fail(`the TFTP form's defaults: ${json(defaults)}`);
  if (await exists("[data-status-line] [data-status-tftp]"))
    fail("the status line shows a TFTP server before one started");

  await evaluate(`(() => {
    const set = (name, value, event) => {
      const input = document.querySelector("[name=" + name + "]");
      if (input.type === "checkbox") input.checked = value;
      else input.value = value;
      input.dispatchEvent(new Event(event, { bubbles: true }));
    };
    set("tftp-folder", ${json(folder)}, "input");
    set("tftp-address", "127.0.0.1", "change");
    set("tftp-port", ${json(String(TFTP_PORT))}, "input");
    set("tftp-minutes", "5", "input");
    set("tftp-any-address", true, "change");
  })()`);
  await until("the loopback note", () => exists("[data-tftp-loopback]"));
  await mouseClick(evaluate, "[data-tftp-start]");
  const address = `127.0.0.1:${TFTP_PORT}`;
  await until("the TFTP server listening", async () => {
    const error = await evaluate(
      `document.querySelector("[data-tftp-error]")?.textContent ?? ""`,
    );
    if (error) fail(`the TFTP server did not start: ${error}`);
    return exists(`[data-tftp-running="${address}"]`);
  });
  await until("the TFTP server in the status line", () =>
    exists(`[data-status-line] [data-status-tftp="${address}"]`),
  );
  step(
    "the TFTP panel started a server on 127.0.0.1, shown in the status line",
  );

  const fetched = await tftpGet(TFTP_PORT, "smoke.cfg");
  if (fetched.data !== SMOKE_CONFIG)
    fail(`a device's fetch from the TFTP server: ${json(fetched)}`);
  const outside = await tftpGet(TFTP_PORT, "../app-data/preferences.json");
  if (outside.error !== 2)
    fail(`a name outside the TFTP folder was not refused: ${json(outside)}`);
  await until("the fetch and the refusal in the TFTP log", () =>
    evaluate(`(() => {
      const row = (file) => document.querySelector('[data-tftp-log-row="' + file + '"]')?.dataset.tftpOutcome;
      return row("smoke.cfg") === "sent" && row("../app-data/preferences.json") === "refused";
    })()`),
  );
  await checkContrast(evaluate, "TFTP panel");
  await screenshot("tftp-panel");
  step(
    "a device fetched a file over TFTP; a name outside the folder was refused; both are in the log",
  );

  await mouseClick(evaluate, "[data-tftp-close]");
  await until(
    "the TFTP panel closed",
    async () => !(await exists("[data-dialog=tftp]")),
  );
  await mouseClick(evaluate, "[data-status-line] [data-tftp-stop]");
  await until(
    "the TFTP server gone from the status line",
    async () => !(await exists("[data-status-line] [data-status-tftp]")),
  );
  const after = await tftpGet(TFTP_PORT, "smoke.cfg", 1500);
  if (!after.noReply) fail(`the stopped TFTP server answered: ${json(after)}`);
  step("Stop in the status line closed the TFTP server's port");
}

/**
 * What a TCP server on 127.0.0.1 sends first (its SSH identification line),
 * or `{ refused }` when nothing listens.
 */
function tcpGreeting(port, wait = 3000) {
  return new Promise((resolve) => {
    const socket = tcpConnect(port, "127.0.0.1");
    let text = "";
    let settled = false;
    const done = (value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      resolve(value);
    };
    const timer = setTimeout(() => done({ text, timedOut: true }), wait);
    socket.on("data", (chunk) => {
      text += chunk.toString("latin1");
      if (text.includes("\n")) done({ text: text.split("\r\n")[0] });
    });
    socket.on("error", (error) => done({ refused: error.code ?? "error" }));
    socket.on("close", () => done({ text, closed: true }));
  });
}

/**
 * The temporary SFTP server (#137): the palette opens its panel, which
 * starts read only, for the open sessions' devices, on port 22 by default.
 * Started on 127.0.0.1 answering any address, it shows the login and host
 * keys made for this start and is in the status line; its port speaks SSH;
 * Stop in the status line closes it.
 */
export async function sftpServer({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const folder = join(userData, "sftp");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "smoke.cfg"), "hostname smoke\n");

  await pressKey(evaluate, "k", "KeyK", CTRL);
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(evaluate, "sftp", '[data-palette-command="sftp-server"]');
  await until("the SFTP panel's form", () =>
    exists("[data-dialog=sftp] [data-sftp-form]"),
  );
  await until("the SFTP panel's addresses", () =>
    evaluate(
      `document.querySelectorAll("[name=sftp-address] option").length > 0`,
    ),
  );
  const defaults = await evaluate(`(() => {
    const field = (name) => document.querySelector("[name=" + name + "]");
    return {
      any: field("sftp-any-address").checked,
      write: field("sftp-allow-write").checked,
      port: field("sftp-port").value,
      minutes: field("sftp-minutes").value,
    };
  })()`);
  if (
    defaults.any ||
    defaults.write ||
    defaults.port !== "22" ||
    defaults.minutes !== "30"
  )
    fail(`the SFTP form's defaults: ${json(defaults)}`);
  if (await exists("[data-status-line] [data-status-sftp]"))
    fail("the status line shows an SFTP server before one started");

  await evaluate(`(() => {
    const set = (name, value, event) => {
      const input = document.querySelector("[name=" + name + "]");
      if (input.type === "checkbox") input.checked = value;
      else input.value = value;
      input.dispatchEvent(new Event(event, { bubbles: true }));
    };
    set("sftp-folder", ${json(folder)}, "input");
    set("sftp-address", "127.0.0.1", "change");
    set("sftp-port", ${json(String(SFTP_PORT))}, "input");
    set("sftp-minutes", "5", "input");
    set("sftp-any-address", true, "change");
  })()`);
  await until("the SFTP loopback note", () => exists("[data-sftp-loopback]"));
  await mouseClick(evaluate, "[data-sftp-start]");
  const address = `127.0.0.1:${SFTP_PORT}`;
  await until("the SFTP server listening", async () => {
    const error = await evaluate(
      `document.querySelector("[data-sftp-error]")?.textContent ?? ""`,
    );
    if (error) fail(`the SFTP server did not start: ${error}`);
    return exists(`[data-sftp-running="${address}"]`);
  });
  const login = await evaluate(`(() => {
    const text = (selector) => document.querySelector(selector)?.textContent ?? "";
    return {
      username: text("[data-sftp-username]"),
      password: text("[data-sftp-password]"),
      keys: [...document.querySelectorAll("[data-sftp-host-key]")].map((key) => key.textContent),
    };
  })()`);
  if (
    login.username.length < 8 ||
    login.password.length < 16 ||
    login.keys.length === 0 ||
    !login.keys.every((key) => key.startsWith("SHA256:"))
  )
    fail(`the SFTP server's login and host keys: ${json(login)}`);
  await until("the SFTP server in the status line", () =>
    exists(`[data-status-line] [data-status-sftp="${address}"]`),
  );
  const greeting = await tcpGreeting(SFTP_PORT);
  if (!greeting.text?.startsWith("SSH-2.0-"))
    fail(`the SFTP server's port does not speak SSH: ${json(greeting)}`);
  await checkContrast(evaluate, "SFTP panel");
  await screenshot("sftp-panel");
  step(
    "the SFTP panel started a server on 127.0.0.1 with a login and host keys of its own; its port speaks SSH; it is in the status line",
  );

  await mouseClick(evaluate, "[data-sftp-close]");
  await until(
    "the SFTP panel closed",
    async () => !(await exists("[data-dialog=sftp]")),
  );
  await mouseClick(evaluate, "[data-status-line] [data-sftp-stop]");
  await until(
    "the SFTP server gone from the status line",
    async () => !(await exists("[data-status-line] [data-status-sftp]")),
  );
  await until("the SFTP server's port closed", async () => {
    const after = await tcpGreeting(SFTP_PORT, 1500);
    return after.refused !== undefined;
  });
  step("Stop in the status line closed the SFTP server's port");
}

/**
 * Fetches `file` from the FTP server on 127.0.0.1:`port` as a device does:
 * logs in, asks for a passive port (`PASV`) and reads the file from it.
 * `{ data, transferPort }`, or `{ error }` with what went wrong.
 */
async function ftpGet(port, { username, password }, file, wait = 5000) {
  const control = tcpConnect(port, "127.0.0.1");
  let text = "";
  let gone = null;
  let wake = () => {};
  control.on("data", (chunk) => {
    text += chunk.toString("latin1");
    wake();
  });
  control.on("error", (error) => {
    gone = error.code ?? "error";
    wake();
  });
  control.on("close", () => {
    gone ??= "closed";
    wake();
  });
  /** The next reply (all here are one line), which must start with `code`. */
  const reply = async (code) => {
    const until = Date.now() + wait;
    while (!text.includes("\r\n")) {
      if (gone) throw new Error(`${gone}, not ${code}`);
      if (Date.now() > until) throw new Error(`no ${code} in time`);
      await new Promise((resolve) => {
        const timer = setTimeout(resolve, 200);
        wake = () => {
          clearTimeout(timer);
          resolve();
        };
      });
    }
    const line = text.slice(0, text.indexOf("\r\n"));
    text = text.slice(line.length + 2);
    if (!line.startsWith(`${code} `)) throw new Error(line);
    return line;
  };
  const say = (command, code) => {
    control.write(`${command}\r\n`);
    return reply(code);
  };
  try {
    await reply(220);
    await say(`USER ${username}`, 331);
    await say(`PASS ${password}`, 230);
    await say("TYPE I", 200);
    const passive = await say("PASV", 227);
    const numbers = passive.match(/\((\d+(?:,\d+){5})\)/)[1].split(",");
    const transferPort = Number(numbers[4]) * 256 + Number(numbers[5]);
    const transfer = tcpConnect(transferPort, "127.0.0.1");
    const received = new Promise((resolve, reject) => {
      const chunks = [];
      transfer.on("data", (chunk) => chunks.push(chunk));
      transfer.on("end", () => resolve(Buffer.concat(chunks).toString()));
      transfer.on("error", reject);
    });
    // Waited for below, or not at all when the server refuses the file.
    received.catch(() => {});
    try {
      await say(`RETR ${file}`, 150);
      const data = await received;
      await reply(226);
      await say("QUIT", 221);
      return { data, transferPort };
    } finally {
      transfer.destroy();
    }
  } catch (error) {
    return { error: String(error.message ?? error) };
  } finally {
    control.destroy();
  }
}

/**
 * The temporary FTP server (#137): the palette opens its panel, which says
 * that FTP is not encrypted and starts read only, for the open sessions'
 * devices, on port 21 by default. Started on 127.0.0.1 answering any
 * address, it shows the login made for this start and is in the status
 * line; a device logs in and fetches a file over a passive port of those
 * the panel names, a path outside the folder and an anonymous login are
 * refused; Stop in the status line closes it.
 */
export async function ftpServer({ evaluate, screenshot, step }) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const SMOKE_CONFIG = "hostname smoke\n";
  const folder = join(userData, "ftp");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "smoke.cfg"), SMOKE_CONFIG);

  await pressKey(evaluate, "k", "KeyK", CTRL);
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(
    evaluate,
    "ftp server",
    '[data-palette-command="ftp-server"]',
  );
  await until("the FTP panel's form", () =>
    exists("[data-dialog=ftp] [data-ftp-form]"),
  );
  await until("the FTP panel's addresses", () =>
    evaluate(
      `document.querySelectorAll("[name=ftp-address] option").length > 0`,
    ),
  );
  const defaults = await evaluate(`(() => {
    const field = (name) => document.querySelector("[name=" + name + "]");
    return {
      any: field("ftp-any-address").checked,
      write: field("ftp-allow-write").checked,
      port: field("ftp-port").value,
      minutes: field("ftp-minutes").value,
      warning: document.querySelector("[data-ftp-warning]")?.textContent ?? "",
    };
  })()`);
  if (
    defaults.any ||
    defaults.write ||
    defaults.port !== "21" ||
    defaults.minutes !== "30" ||
    !defaults.warning.includes("not encrypted")
  )
    fail(`the FTP form's defaults: ${json(defaults)}`);
  if (await exists("[data-status-line] [data-status-ftp]"))
    fail("the status line shows an FTP server before one started");

  await evaluate(`(() => {
    const set = (name, value, event) => {
      const input = document.querySelector("[name=" + name + "]");
      if (input.type === "checkbox") input.checked = value;
      else input.value = value;
      input.dispatchEvent(new Event(event, { bubbles: true }));
    };
    set("ftp-folder", ${json(folder)}, "input");
    set("ftp-address", "127.0.0.1", "change");
    set("ftp-port", ${json(String(FTP_PORT))}, "input");
    set("ftp-minutes", "5", "input");
    set("ftp-any-address", true, "change");
  })()`);
  await until("the FTP loopback note", () => exists("[data-ftp-loopback]"));
  await mouseClick(evaluate, "[data-ftp-start]");
  const address = `127.0.0.1:${FTP_PORT}`;
  await until("the FTP server listening", async () => {
    const error = await evaluate(
      `document.querySelector("[data-ftp-error]")?.textContent ?? ""`,
    );
    if (error) fail(`the FTP server did not start: ${error}`);
    return exists(`[data-ftp-running="${address}"]`);
  });
  const login = await evaluate(`(() => {
    const text = (selector) => document.querySelector(selector)?.textContent ?? "";
    return {
      username: text("[data-ftp-username]"),
      password: text("[data-ftp-password]"),
      ports: text("[data-ftp-passive-ports]"),
    };
  })()`);
  if (
    login.username.length < 8 ||
    login.password.length < 16 ||
    !/^\d+-\d+$/.test(login.ports)
  )
    fail(`the FTP server's login and passive ports: ${json(login)}`);
  await until("the FTP server in the status line", () =>
    exists(`[data-status-line] [data-status-ftp="${address}"]`),
  );

  const [first, last] = login.ports.split("-").map(Number);
  // The server closes a connection as it answers QUIT, or once the file is
  // sent, and the device below closes its end on reading that. The app's
  // end can then be seen (CLOSING) with the device's already gone.
  connections.allow(FTP_PORT);
  for (let port = first; port <= last; port++) connections.allow(port);
  const fetched = await ftpGet(FTP_PORT, login, "smoke.cfg");
  if (
    fetched.data !== SMOKE_CONFIG ||
    fetched.transferPort < first ||
    fetched.transferPort > last
  )
    fail(`a device's fetch from the FTP server: ${json(fetched)}`);
  const outside = await ftpGet(FTP_PORT, login, "../app-data/preferences.json");
  if (!outside.error?.startsWith("550"))
    fail(`a path outside the FTP folder was not refused: ${json(outside)}`);
  const anonymous = await ftpGet(
    FTP_PORT,
    { username: "anonymous", password: "smoke@example.com" },
    "smoke.cfg",
  );
  if (!anonymous.error?.startsWith("530"))
    fail(`an anonymous login was not refused: ${json(anonymous)}`);
  await until("the fetch and the refusals in the FTP log", () =>
    evaluate(`(() => {
      const row = (file) => document.querySelector('[data-ftp-log-row="' + file + '"]')?.dataset.ftpOutcome;
      return row("/smoke.cfg") === "sent" && row("../app-data/preferences.json") === "refused" && row("anonymous") === "refused";
    })()`),
  );
  await checkContrast(evaluate, "FTP panel");
  await screenshot("ftp-panel");
  step(
    "the FTP panel started a server on 127.0.0.1 with a login of its own, said not to be encrypted; a device fetched a file over a passive port; a path outside the folder and an anonymous login were refused",
  );

  await mouseClick(evaluate, "[data-ftp-close]");
  await until(
    "the FTP panel closed",
    async () => !(await exists("[data-dialog=ftp]")),
  );
  await mouseClick(evaluate, "[data-status-line] [data-ftp-stop]");
  await until(
    "the FTP server gone from the status line",
    async () => !(await exists("[data-status-line] [data-status-ftp]")),
  );
  await until("the FTP server's port closed", async () => {
    const after = await tcpGreeting(FTP_PORT, 1500);
    return after.refused !== undefined;
  });
  step("Stop in the status line closed the FTP server's port");
}
