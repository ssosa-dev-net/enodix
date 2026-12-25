// Areas of the end-to-end smoke test (scripts/smoke.mjs). Imports (CSV, SecureCRT, MobaXterm, PuTTY, OpenSSH, Nornir, Ansible) and the
// export.

import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  fail,
  mouseClick,
  openRoot,
  until,
  userData,
  workspace,
} from "./helpers.mjs";

/**
 * PuTTY import (#139): a `.reg` export with a serial
 * session, a session with an old cipher above the warning line, a raw
 * session that is not supported and a proxy password that is never read;
 * the files written, a dword read as hexadecimal, and no secret in them or
 * on screen.
 */
export async function puttyImport({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=putty-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const secret = "MADE-UP-PROXY-PASSWORD";
  const key = (name) =>
    `[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\${name}]`;
  const exportFile = join(userData, "putty.reg");
  writeFileSync(
    exportFile,
    [
      "Windows Registry Editor Version 5.00",
      "",
      key("Default%20Settings"),
      '"HostName"=""',
      "",
      key("pty-router"),
      '"HostName"="ptyops@192.0.2.90"',
      '"PortNumber"=dword:000008ae',
      '"Protocol"="ssh"',
      '"Cipher"="des,aes,WARN"',
      '"BackspaceIsDelete"=dword:00000000',
      '"ProxyMethod"=dword:00000002',
      '"ProxyHost"="proxy.example.net"',
      '"ProxyPassword"="' + secret + '"',
      "",
      key("pty-console"),
      '"Protocol"="serial"',
      '"SerialLine"="COM7"',
      '"SerialSpeed"=dword:00002580',
      "",
      key("pty-raw"),
      '"HostName"="192.0.2.91"',
      '"PortNumber"=dword:00001b59',
      '"Protocol"="raw"',
      "",
    ].join("\r\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-putty-import]");
  await until("the PuTTY import tab", () => atStep("file"));
  await evaluate(`(() => {
    const target = document.querySelector("${dialog} select[name=session-target]");
    target.value = "";
    target.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm({ "session-file": exportFile }, `${dialog} form`);
  await until("the PuTTY preview", () => atStep("preview"));
  const rows = await evaluate(
    `[...document.querySelectorAll("${dialog} [data-preview-host]")].map((row) => row.dataset.previewHost + ":" + row.dataset.outcome).join(" ")`,
  );
  const expected = "pty-router:create pty-console:create pty-raw:create";
  if (rows !== expected) fail(`the PuTTY preview rows ${json(rows)}`);
  if ((await text(dialog)).includes(secret))
    fail("the PuTTY preview shows the stored password");
  await screenshot("putty-preview");
  await clickOn(`${dialog} [data-session-import=import]`);
  await until("the PuTTY report", () => atStep("report"));
  const router = readFileSync(join(workspace, "pty-router.yaml"), "utf8");
  const wanted = `address: 192.0.2.90\nprotocol: ssh\nport: 2222\ncredential_profile: ptyops\nlegacy_crypto: true\nbackspace: control-h\n`;
  if (router !== wanted) fail(`pty-router.yaml holds ${json(router)}`);
  // A raw session is a raw TCP host (#133).
  const raw = readFileSync(join(workspace, "pty-raw.yaml"), "utf8");
  if (raw !== `address: 192.0.2.91\nprotocol: raw\nport: 7001\n`)
    fail(`pty-raw.yaml holds ${json(raw)}`);
  if ((await text(dialog)).includes(secret))
    fail("the PuTTY report shows the stored password");
  rmSync(join(workspace, "pty-router.yaml"));
  rmSync(join(workspace, "pty-console.yaml"));
  rmSync(join(workspace, "pty-raw.yaml"));
  await clickOn(`${dialog} [data-session-import=close]`);
  await until(
    "the PuTTY import tab closed",
    async () => !(await exists(dialog)),
  );
  step(
    "a PuTTY .reg export is previewed and imported with its port read as hexadecimal, an old cipher turning Legacy crypto on, a raw session imported as a raw host, and its proxy password never read",
  );
}

/**
 * SSH config import (#143): a config with an `Include`, a user with a key
 * file (proposed as a credential profile the user can name, the key never
 * copied), a ProxyJump to another host of the file, a legacy algorithm, a
 * forward and a keepalive; the files written say it all and the key path
 * appears in no host file.
 */
export async function sshConfigImport({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=ssh-config-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const keyFile = join(userData, "smoke-ssh-key").replaceAll("\\", "/");
  const included = join(userData, "smoke-ssh-included.conf").replaceAll(
    "\\",
    "/",
  );
  const configFile = join(userData, "smoke-ssh-config");
  writeFileSync(included, "Host ssh-inc\n  HostName 192.0.2.62\n");
  writeFileSync(
    configFile,
    [
      `Include ${included}`,
      "",
      "Host ssh-core",
      "  HostName 192.0.2.60",
      "  User sshops",
      `  IdentityFile ${keyFile}`,
      "  ProxyJump ssh-gw",
      "  HostKeyAlgorithms +ssh-rsa",
      "  LocalForward 18443 192.0.2.60:443",
      "  ServerAliveInterval 20",
      "",
      "Host ssh-gw",
      "  HostName 192.0.2.61",
      "",
      "Match host *.corp",
      "  User nobody",
      "",
    ].join("\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-ssh-config-import]");
  await until("the SSH config import tab", () => atStep("file"));
  await evaluate(`(() => {
    const target = document.querySelector("${dialog} select[name=ssh-config-target]");
    target.value = "";
    target.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm({ "ssh-config-file": configFile }, `${dialog} form`);
  await until("the SSH config preview", () => atStep("preview"));
  const rows = await evaluate(
    `[...document.querySelectorAll("${dialog} [data-preview-host]")].map((row) => row.dataset.previewHost + ":" + row.dataset.outcome).join(" ")`,
  );
  const expected = "ssh-inc:create ssh-core:create ssh-gw:create";
  if (rows !== expected) fail(`the SSH config preview rows ${json(rows)}`);
  if (!(await exists(`${dialog} [data-preview-included-entry]`)))
    fail("the preview does not list the included file");
  if (!(await exists(`${dialog} [data-proposed-profile=sshops]`)))
    fail("the preview proposes no credential profile for sshops");
  const name = await evaluate(
    `document.querySelector("${dialog} [data-proposed-profile=sshops] input").value`,
  );
  if (name !== "sshops") fail(`the proposed profile is named ${json(name)}`);
  if (!(await exists(`${dialog} [data-preview-skipped-entry=Match]`)))
    fail("the Match block is not listed as left out");
  await screenshot("ssh-config-preview");
  await clickOn(`${dialog} [data-ssh-config=import]`);
  await until("the SSH config report", () => atStep("report"));
  const core = readFileSync(join(workspace, "ssh-core.yaml"), "utf8");
  for (const wanted of [
    "address: 192.0.2.60",
    "credential_profile: sshops",
    "jump_host: ssh-gw.yaml",
    "legacy_crypto: true",
    "keepalive: 20",
    "L 18443:192.0.2.60:443",
  ]) {
    if (!core.includes(wanted)) fail(`ssh-core.yaml lacks ${wanted}: ${core}`);
  }
  if (core.includes("smoke-ssh-key"))
    fail("the key file path was written to the host");
  if (!existsSync(join(workspace, "ssh-inc.yaml")))
    fail("the included host was not imported");
  if (!(await exists(`${dialog} [data-report-file]`)))
    fail("the report does not list the included file");
  if (!(await exists(`${dialog} [data-report-profile=sshops][data-created]`)))
    fail("the report does not list the profile as created");
  for (const file of ["ssh-core", "ssh-gw", "ssh-inc"])
    rmSync(join(workspace, `${file}.yaml`));
  await clickOn(`${dialog} [data-ssh-config=close]`);
  await until(
    "the SSH config import tab closed",
    async () => !(await exists(dialog)),
  );
  step(
    "an SSH config with an Include is previewed with its included file listed, the user and key file proposed as a credential profile, a Match block left out, then imported with the jump host, legacy crypto, forward and keepalive set and the key path in no host file",
  );
}

/**
 * MobaXterm import (#140): a `.mxtsessions` export with a folder, a gateway
 * that is another session, a session type that is not supported and a
 * password section that is never read; the files written and no secret in
 * them or on screen.
 */
export async function mobaXtermImport({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=mobaxterm-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const secret = "MADE-UP-ENCRYPTED-PASSWORD";
  const terminal =
    "MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,54%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%1%-1";
  const ssh = (host, user, gateway) =>
    `0%${host}%22%${user}%%-1%-1%%${gateway}%22%${user}%0%0%0%%%-1%0%0%0%%1080`;
  const exportFile = join(userData, "mobaxterm.mxtsessions");
  writeFileSync(
    exportFile,
    [
      "[Bookmarks]",
      "SubRep=",
      "ImgNum=42",
      `mbx-bastion=#109#${ssh("192.0.2.80", "mbxops", "")}#${terminal}#0# #-1`,
      "[Bookmarks_1]",
      "SubRep=Lab",
      "ImgNum=41",
      `mbx-core=#109#${ssh("192.0.2.81", "mbxops", "192.0.2.80")}#${terminal}#0# #-1`,
      `mbx-desktop=#91#4%192.0.2.82%3389%%%-1#${terminal}#0# #-1`,
      "[Passwords]",
      `mbxops@192.0.2.80=${secret}`,
      "",
    ].join("\r\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-mobaxterm-import]");
  await until("the MobaXterm import tab", () => atStep("file"));
  await evaluate(`(() => {
    const target = document.querySelector("${dialog} select[name=session-target]");
    target.value = "";
    target.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm({ "session-file": exportFile }, `${dialog} form`);
  await until("the MobaXterm preview", () => atStep("preview"));
  const rows = await evaluate(
    `[...document.querySelectorAll("${dialog} [data-preview-host]")].map((row) => row.dataset.previewHost + ":" + row.dataset.outcome).join(" ")`,
  );
  const expected = "mbx-bastion:create mbx-core:create mbx-desktop:skip";
  if (rows !== expected) fail(`the MobaXterm preview rows ${json(rows)}`);
  if ((await text(dialog)).includes(secret))
    fail("the MobaXterm preview shows the stored password");
  await screenshot("mobaxterm-preview");
  await clickOn(`${dialog} [data-session-import=import]`);
  await until("the MobaXterm report", () => atStep("report"));
  const core = readFileSync(join(workspace, "Lab", "mbx-core.yaml"), "utf8");
  const wanted = `address: 192.0.2.81\nprotocol: ssh\nport: 22\ncredential_profile: mbxops\njump_host: mbx-bastion.yaml\nterminal_type: xterm\n`;
  if (core !== wanted) fail(`mbx-core.yaml holds ${json(core)}`);
  if (existsSync(join(workspace, "Lab", "mbx-desktop.yaml")))
    fail("the RDP session was imported");
  if ((await text(dialog)).includes(secret))
    fail("the MobaXterm report shows the stored password");
  rmSync(join(workspace, "Lab", "mbx-core.yaml"));
  rmSync(join(workspace, "mbx-bastion.yaml"));
  await clickOn(`${dialog} [data-session-import=close]`);
  await until(
    "the MobaXterm import tab closed",
    async () => !(await exists(dialog)),
  );
  step(
    "a MobaXterm export is previewed and imported with its gateway as the jump host, an RDP session listed, and its passwords never read",
  );
}

/**
 * SecureCRT import (#138): an XML export with a folder, a serial session, a
 * jump host, a protocol that is not supported and a stored password; the
 * profiles proposed for the usernames; the files written and no secret in
 * them or on screen.
 */
export async function secureCrtImport({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=securecrt-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const secret = "MADE-UP-STORED-SECRET";
  const exportFile = join(userData, "securecrt.xml");
  writeFileSync(
    exportFile,
    [
      '<?xml version="1.0" encoding="UTF-8"?>',
      '<VanDyke version="3.0"><key name="Sessions">',
      '<key name="Lab"><key name="crt-core">',
      '<string name="Protocol Name">SSH2</string>',
      '<string name="Hostname">192.0.2.71</string>',
      '<dword name="[SSH2] Port">22</dword>',
      '<string name="Username">crtops</string>',
      `<string name="Password V2">02:${secret}</string>`,
      '<string name="Firewall Name">Session:crt-bastion</string>',
      "</key></key>",
      '<key name="crt-bastion">',
      '<string name="Protocol Name">SSH2</string>',
      '<string name="Hostname">192.0.2.70</string>',
      '<string name="Username">crtops</string>',
      "</key>",
      '<key name="crt-old"><string name="Protocol Name">SSH1</string>',
      '<string name="Hostname">192.0.2.72</string></key>',
      "</key></VanDyke>",
    ].join("\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-securecrt-import]");
  await until("the SecureCRT import tab", () => atStep("file"));
  await evaluate(`(() => {
    const target = document.querySelector("${dialog} select[name=session-target]");
    target.value = "";
    target.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await fillForm({ "session-file": exportFile }, `${dialog} form`);
  await until("the SecureCRT preview", () => atStep("preview"));
  const rows = await evaluate(
    `[...document.querySelectorAll("${dialog} [data-preview-host]")].map((row) => row.dataset.previewHost + ":" + row.dataset.outcome).join(" ")`,
  );
  const expected = "crt-core:create crt-bastion:create crt-old:skip";
  if (rows !== expected) fail(`the SecureCRT preview rows ${json(rows)}`);
  if (!(await exists(`${dialog} [data-proposed-profile="crtops"]`)))
    fail("the SecureCRT preview does not propose a profile for crtops");
  const left = await text(`${dialog} [data-preview-skipped]`);
  if (!left.includes("1 thing")) fail(`the left out summary: ${left}`);
  const shown = await text(dialog);
  if (shown.includes(secret)) fail("the preview shows the stored password");
  await screenshot("securecrt-preview");
  await evaluate(`(() => {
    const input = document.querySelector("${dialog} input[name=session-profile-0]");
    input.value = "crt-login";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await clickOn(`${dialog} [data-session-import=import]`);
  await until("the SecureCRT report", () => atStep("report"));
  if (!(await exists(`${dialog} [data-report-profile="crt-login"]`)))
    fail("the SecureCRT report does not say which profile to set up");
  const core = readFileSync(join(workspace, "Lab", "crt-core.yaml"), "utf8");
  const wanted = `address: 192.0.2.71\nprotocol: ssh\nport: 22\ncredential_profile: crt-login\njump_host: crt-bastion.yaml\n`;
  if (core !== wanted) fail(`crt-core.yaml holds ${json(core)}`);
  if (existsSync(join(workspace, "crt-old.yaml")))
    fail("the SSH1 session was imported");
  for (const file of [
    join(workspace, "Lab", "crt-core.yaml"),
    join(workspace, "crt-bastion.yaml"),
  ]) {
    if (readFileSync(file, "utf8").includes(secret))
      fail(`${file} holds the stored password`);
  }
  if ((await text(dialog)).includes(secret))
    fail("the report shows the stored password");
  await screenshot("securecrt-report");
  rmSync(join(workspace, "Lab", "crt-core.yaml"));
  rmSync(join(workspace, "crt-bastion.yaml"));
  await clickOn(`${dialog} [data-session-import=close]`);
  await until(
    "the SecureCRT import tab closed",
    async () => !(await exists(dialog)),
  );
  step(
    "a SecureCRT export is previewed with its profiles proposed and its stored password left behind, then imported with its jump host",
  );
}

/**
 * Export hosts… (#148): the add menu's last entry is there. The system's
 * save dialog cannot be driven, so the command behind it is called through
 * the page with a file in the user data folder: a CSV of the hosts a filter
 * shows, and the JSON of the same. The notice (`[data-export-notice]`)
 * only follows the save dialog, which cannot be answered from here, so it
 * is not checked.
 */
export async function exportHosts({ evaluate, step }) {
  const json = (value) => JSON.stringify(value);
  await mouseClick(evaluate, "[data-add-menu]");
  await until("the add menu lists Export hosts…", async () =>
    evaluate(
      `document.querySelector("[data-add-entries] [data-add=export][data-export-hosts]")?.textContent.trim() === "Export hosts…"`,
    ),
  );
  const last = await evaluate(
    `[...document.querySelectorAll("[data-add-entries] [data-add]")].pop()?.dataset.add`,
  );
  if (last !== "export") fail(`Export hosts… is not the last entry (${last})`);
  await mouseClick(evaluate, "[data-add-menu]");
  await until("the add menu closed", async () =>
    evaluate(`!document.querySelector("[data-add-entries]")`),
  );

  const root = await openRoot(evaluate);
  // The command's promise is awaited: plain `evaluate` returns it unsettled.
  const invoke = async (path, conditions) => {
    const { result, exceptionDetails } = await evaluate.devtools.send(
      "Runtime.evaluate",
      {
        expression: `window.__TAURI_INTERNALS__.invoke("hosts_export", { workspace: ${json(root)}, filter: { name: "", conditions: ${json(conditions)} }, path: ${json(path)} })`,
        awaitPromise: true,
        returnByValue: true,
      },
    );
    if (exceptionDetails) {
      const detail = exceptionDetails.exception?.description ?? "";
      fail(`hosts_export failed: ${exceptionDetails.text} ${detail}`);
    }
    return result.value;
  };
  const everything = join(userData, "export-all.csv");
  const some = join(userData, "export-some.json");
  // A host with a secret in a custom field named like one: it is exported
  // (the host is) without the secret, and the result says what was left out.
  const secret = "export-probe-secret-7";
  const probe = join(workspace, "export-probe.yaml");
  writeFileSync(
    probe,
    `address: 192.0.2.77
custom:
  password: ${secret}
  circuit: CID-148
`,
  );
  let probed = null;
  await until("the workspace has the export probe host", async () => {
    probed = await invoke(some, [{ field: "text", value: "export-probe" }]);
    return probed.hosts === 1;
  });
  if (!probed.leftOut.some((entry) => entry.includes("password")))
    fail(`the export does not say it left the password out: ${json(probed)}`);
  const all = await invoke(everything, []);
  const csv = readFileSync(everything, "utf8");
  if (!csv.startsWith("﻿name,address"))
    fail(
      `the CSV does not start with the import's columns: ${csv.slice(0, 40)}`,
    );
  if (all.hosts < 1) fail("the export of everything holds no host");
  await invoke(some, []);
  const first = JSON.parse(readFileSync(some, "utf8")).hosts[0].name;
  const one = await invoke(some, [{ field: "text", value: first }]);
  const inventory = JSON.parse(readFileSync(some, "utf8"));
  if (
    one.hosts < 1 ||
    one.hosts > all.hosts ||
    inventory.hosts.length !== one.hosts ||
    !inventory.hosts.some((host) => host.name === first)
  )
    fail(`the JSON export of the filter is wrong: ${json(one)} for ${first}`);
  const probeText = readFileSync(everything, "utf8");
  if (!probeText.includes("export-probe") || !probeText.includes("CID-148"))
    fail("the export of everything lacks the probe host and its circuit");
  await invoke(some, [{ field: "text", value: "export-probe" }]);
  for (const file of [everything, some])
    if (readFileSync(file, "utf8").includes(secret))
      fail(`${file} holds the probe's password`);
  rmSync(probe);
  rmSync(everything);
  rmSync(some);
  step(
    "Export hosts… ends the add menu, and its command writes the hosts a filter shows as CSV in the import's columns, or as the inventory JSON, with no secret",
  );
}

/**
 * CSV import: a spreadsheet saved by a European Excel (semicolons, a
 * byte-order mark, quoted values) is mapped, previewed, imported into the
 * top of the workspace with one existing host confirmed, then imported again
 * without confirming anything.
 */
export async function csvImport({
  evaluate,
  fillForm,
  text,
  mouse,
  centreOf,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=csv-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const csvFile = join(userData, "inventory.csv");
  writeFileSync(
    csvFile,
    "\uFEFF" +
      [
        "Hostname;Management IP;Vendor;Folder;Tags;Password;Owner",
        'imp-1;10.9.0.1;Arista;Europe/Madrid;"core, dc1";hunter2;noc',
        "imp-2;10.9.0.2;Cisco;Europe/Paris;;;",
        "odd;192.0.2.99;Juniper;;;;",
        ";;;;;;",
        "bad:name;10.9.0.5;;;;;",
        "imp-port;10.9.0.6:2222;;;;;",
        "",
      ].join("\r\n"),
  );
  const oddFile = join(workspace, "odd.yaml");
  const oddBefore = readFileSync(oddFile, "utf8");

  const importTabs = () =>
    evaluate(
      `document.querySelectorAll(".slot.view[data-view-slot=csv-import]").length`,
    );
  // Opened from the Hosts view's add control, or from a folder's context
  // menu (`fromFolder`), whose folder is then the target.
  const readFile = async (fromFolder) => {
    if (fromFolder === undefined) {
      await clickOn("[data-add-menu]");
      await clickOn("[data-add-entries] [data-open-csv-import]");
    } else {
      await mouseClick(
        evaluate,
        `nav button[data-item=folder][data-path="${fromFolder}"]`,
        { button: "right" },
      );
      await until("the folder's context menu", () =>
        exists("[role=menu] [data-menu=import-csv]"),
      );
      await clickOn("[role=menu] [data-menu=import-csv]");
    }
    await until("the CSV import tab", () => atStep("file"));
    if (
      !(await exists(".slot.view[data-view-slot=csv-import][data-view-active]"))
    )
      fail("the CSV import tab is not the active pane's shown tab");
    if (!(await exists("nav [data-host]")))
      fail("the tree is not in view beside the CSV import tab");
    await fillForm({ "csv-file": csvFile }, `${dialog} form`);
    await until("the column mapping", () => atStep("map"));
    if (fromFolder !== undefined) {
      const target = await evaluate(
        `document.querySelector("${dialog} select[name=csv-target]").value`,
      );
      if (target !== fromFolder)
        fail(`the CSV import opened on ${fromFolder} targets ${json(target)}`);
    }
  };
  const choices = () =>
    evaluate(
      `[...document.querySelectorAll("${dialog} select[name^=csv-column-]")].map((s) => s.value).join(" ")`,
    );
  const preview = async () => {
    await evaluate(`(() => {
      const target = document.querySelector("${dialog} select[name=csv-target]");
      target.value = "";
      target.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await clickOn(`${dialog} [data-csv=preview]`);
    await until("the import preview", () => atStep("preview"));
  };
  const outcomes = () =>
    evaluate(`[...document.querySelectorAll("${dialog} [data-preview-row]")].map(
      (row) => row.dataset.previewRow + ":" + row.dataset.outcome,
    ).join(" ")`);
  const counts = () =>
    evaluate(`[...document.querySelectorAll("${dialog} [data-report]")].map(
      (section) => section.dataset.report + "=" + section.dataset.count,
    ).join(" ")`);
  const runImport = async () => {
    await clickOn(`${dialog} [data-csv=import]`);
    await until("the import report", () => atStep("report"));
  };

  // The file is read with its byte-order mark and semicolons, and the
  // columns are mapped from their headers; the password is never mapped.
  await readFile();
  const suggested =
    "field:name field:address field:vendor folderPath tags ignore custom";
  await until(
    `the suggested mapping ${suggested}`,
    async () => (await choices()) === suggested,
  );
  await screenshot("csv-mapping");
  step("a semicolon CSV with a byte-order mark is read and its columns mapped");

  // The preview shows every row's fate and writes nothing.
  await preview();
  const expected = "2:create 3:create 4:exists 5:skip 6:fail 7:fail";
  await until(
    `the preview rows ${expected}`,
    async () => (await outcomes()) === expected,
  );
  if (!(await exists(`${dialog} [data-preview-skipped-column="Password"]`))) {
    fail("the preview does not say the password column is left out");
  }
  if (
    !(await text(`${dialog} [data-preview-folders]`)).includes("Europe/Madrid")
  ) {
    fail("the preview does not list the new folders");
  }
  if (existsSync(join(workspace, "Europe"))) fail("the preview wrote folders");
  await screenshot("csv-preview");
  step(
    "the preview lists new, existing, empty and failing rows, writing nothing",
  );

  // Importing with the existing host confirmed: folders made under the
  // target, the confirmed host updated, the report complete.
  await clickOn(`${dialog} [data-replace="odd.yaml"]`);
  await until("the Import button counting 3 hosts", async () =>
    /Import\s+3\s+hosts/.test(await text(`${dialog} [data-csv=import]`)),
  );
  await runImport();
  const first = "created=2 updated=1 skipped=2 failed=2";
  await until(`the report ${first}`, async () => (await counts()) === first);
  const failed = await text(`${dialog} [data-report=failed]`);
  if (!failed.includes("Row 6")) fail(`the failed row: ${failed}`);
  // An address with its port, refused as New host refuses it (#131).
  if (
    !failed.includes("Row 7") ||
    !failed.includes("write the address without the port (10.9.0.6)")
  )
    fail(`the failed row with a port: ${failed}`);
  if (existsSync(join(workspace, "imp-port.yaml")))
    fail("the row with a port in its address was imported");
  // New hosts come with the next step: connecting, and a profile (#116).
  if (
    !(await text(`${dialog} [data-report-next]`)).includes(
      "name a credential profile",
    )
  ) {
    fail("the CSV report does not say what to do next");
  }
  await screenshot("csv-report");
  const madrid = readFileSync(
    join(workspace, "Europe", "Madrid", "imp-1.yaml"),
    "utf8",
  );
  const expectedMadrid =
    "address: 10.9.0.1\nvendor: Arista\ntags:\n- core\n- dc1\ncustom:\n  Owner: noc\n";
  if (madrid !== expectedMadrid) fail(`imp-1.yaml holds ${json(madrid)}`);
  if (!existsSync(join(workspace, "Europe", "Paris", "imp-2.yaml"))) {
    fail("imp-2 was not created in Europe/Paris");
  }
  const odd = readFileSync(oddFile, "utf8");
  if (
    !odd.includes("address: 192.0.2.99\n") ||
    !odd.includes("vendor: Juniper\n") ||
    !odd.includes("role: mainframe\n")
  ) {
    fail(`the confirmed odd.yaml holds ${json(odd)} (was ${json(oddBefore)})`);
  }
  // The tree beside the tab shows what the import wrote, the tab still open.
  await until("the imported folder in the tree beside the tab", () =>
    exists('nav button[data-item=folder][data-path="Europe"]'),
  );
  if (!(await atStep("report"))) fail("the CSV import tab left its report");
  await clickOn(`${dialog} [data-csv=close]`);
  await until("the CSV import tab closed", async () => !(await exists(dialog)));
  step(
    "importing creates folders under the target, replaces only the confirmed host and reports every row, the tree updating beside the tab",
  );

  // Again, from a folder's context menu (its folder the target), confirming
  // nothing: every host exists now and none is written. Opening the import
  // again meanwhile brings its one tab forward.
  const madridBefore = readFileSync(
    join(workspace, "Europe", "Madrid", "imp-1.yaml"),
  );
  writeFileSync(oddFile, oddBefore);
  await readFile("Europe");
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-csv-import]");
  await until("the CSV import still at its mapping", () => atStep("map"));
  if ((await importTabs()) !== 1)
    fail(`opening the CSV import twice made ${await importTabs()} tabs`);
  await preview();
  await until(
    "every host existing",
    async () =>
      (await outcomes()) === "2:exists 3:exists 4:exists 5:skip 6:fail 7:fail",
  );
  // Nothing new and nothing ticked: "Import 0 hosts" is off (#131), on
  // once a host is ticked, off again when it is not.
  const importButton = `document.querySelector("${dialog} [data-csv=import]")`;
  await until("Import 0 hosts, disabled", () =>
    evaluate(
      `${importButton}.disabled && ${importButton}.textContent.replace(/\\s+/g, " ").includes("Import 0 hosts")`,
    ),
  );
  await clickOn(`${dialog} [data-replace="odd.yaml"]`);
  await until("Import 1 host, enabled", () =>
    evaluate(`!${importButton}.disabled`),
  );
  await clickOn(`${dialog} [data-replace="odd.yaml"]`);
  await until("Import 0 hosts, disabled again", () =>
    evaluate(`${importButton}.disabled`),
  );
  if (readFileSync(oddFile, "utf8") !== oddBefore)
    fail("odd.yaml was overwritten");
  if (
    !readFileSync(join(workspace, "Europe", "Madrid", "imp-1.yaml")).equals(
      madridBefore,
    )
  ) {
    fail("imp-1.yaml was overwritten");
  }
  await clickOn(`${dialog} [data-csv=cancel]`);
  await until("the CSV import tab closed", async () => !(await exists(dialog)));
  step(
    "a re-import from a folder's menu, in the one tab, offers no import with nothing new or ticked",
  );

  // A first export's mistake: no row of column names. The first device is
  // read as the columns, and the preview is refused saying what to add
  // (#116); a file that is not there is said plainly.
  const headless = join(userData, "no-header.csv");
  writeFileSync(headless, "r7,10.9.0.7,ISR4321\r\nr8,10.9.0.8,ISR4321\r\n");
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-csv-import]");
  await until("the CSV import tab", () => atStep("file"));
  await fillForm({ "csv-file": join(userData, "gone.csv") }, `${dialog} form`);
  await until("the missing file said", async () =>
    (await text(`${dialog} [data-csv-error]`)).includes(
      "there is no such file; check the path",
    ),
  );
  await fillForm({ "csv-file": headless }, `${dialog} form`);
  await until("the column mapping", () => atStep("map"));
  await clickOn(`${dialog} [data-csv=preview]`);
  await until("the missing column names said", async () =>
    (await text(`${dialog} [data-csv-error]`)).includes(
      "the first row looks like a device: the first row must name the columns",
    ),
  );
  await screenshot("csv-no-header");
  await clickOn(`${dialog} [data-csv=cancel]`);
  await until("the CSV import tab closed", async () => !(await exists(dialog)));
  step(
    "a CSV file with no row of column names, and one that is not there, say what to do",
  );

  // Settings, a port written after the address, and a profile proposed for
  // each username (#142): the headers suggest the mapping, a value the app
  // refuses fails its row, and the report says which profiles to set up.
  const settingsFile = join(userData, "settings.csv");
  writeFileSync(
    settingsFile,
    [
      "Name,IP,Protocol,Port,Username,Environment",
      "set-1,10.9.1.1:2200,ssh,,admin,lab",
      "set-2,10.9.1.2,telnet,2323,admin,",
      "set-3,10.9.1.3,ftp,,ops,",
      "",
    ].join("\r\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-csv-import]");
  await until("the CSV import tab", () => atStep("file"));
  await fillForm({ "csv-file": settingsFile }, `${dialog} form`);
  await until("the column mapping", () => atStep("map"));
  const suggestedSettings =
    "field:name field:address setting:protocol setting:port username setting:environment";
  await until(
    `the suggested mapping ${suggestedSettings}`,
    async () => (await choices()) === suggestedSettings,
  );
  await clickOn(`${dialog} [data-csv-split-port]`);
  await preview();
  const settingsRows = "2:create 3:create 4:fail";
  await until(
    `the preview rows ${settingsRows}`,
    async () => (await outcomes()) === settingsRows,
  );
  if (!(await exists(`${dialog} [data-proposed-profile="admin"]`)))
    fail("the preview does not propose a profile for admin");
  // Only the usernames of rows that would be written are proposed.
  if (await exists(`${dialog} [data-proposed-profile="ops"]`))
    fail("the preview proposes a profile for the failing row's user");
  await evaluate(`(() => {
    const input = document.querySelector("${dialog} input[name=csv-profile-0]");
    input.value = "lab-admin";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await runImport();
  const settingsCounts = "created=2 updated=0 skipped=0 failed=1";
  await until(
    `the report ${settingsCounts}`,
    async () => (await counts()) === settingsCounts,
  );
  const refused = await text(`${dialog} [data-report=failed]`);
  if (!refused.includes("column Protocol"))
    fail(`the refused protocol: ${refused}`);
  if (!(await exists(`${dialog} [data-report-profile="lab-admin"]`)))
    fail("the report does not say which profile to set up");
  const setFirst = readFileSync(join(workspace, "set-1.yaml"), "utf8");
  const wantFirst =
    "address: 10.9.1.1\nprotocol: ssh\nport: 2200\ncredential_profile: lab-admin\nenvironment: lab\n";
  if (setFirst !== wantFirst) fail(`set-1.yaml holds ${json(setFirst)}`);
  const setSecond = readFileSync(join(workspace, "set-2.yaml"), "utf8");
  const wantSecond =
    "address: 10.9.1.2\nprotocol: telnet\nport: 2323\ncredential_profile: lab-admin\n";
  if (setSecond !== wantSecond) fail(`set-2.yaml holds ${json(setSecond)}`);
  if (existsSync(join(workspace, "set-3.yaml")))
    fail("the row with a protocol the app refuses was imported");
  // The hosts are not needed by what follows.
  rmSync(join(workspace, "set-1.yaml"));
  rmSync(join(workspace, "set-2.yaml"));
  await clickOn(`${dialog} [data-csv=close]`);
  await until("the CSV import tab closed", async () => !(await exists(dialog)));
  step(
    "a CSV maps settings from their headers, splits a port off the address, fails a refused value and proposes a profile for each username",
  );
}

/**
 * Nornir import: a simple inventory (hosts, groups and defaults files) into
 * the Europe folder the CSV import made: inherited values, groups as tags,
 * data as custom fields, passwords never written, and a re-import that
 * overwrites nothing.
 */
export async function nornirImport({
  evaluate,
  fillForm,
  text,
  mouse,
  centreOf,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=nornir-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const files = {
    "nornir-hosts": join(userData, "nornir-hosts.yaml"),
    "nornir-groups": join(userData, "nornir-groups.yaml"),
    "nornir-defaults": join(userData, "nornir-defaults.yaml"),
  };
  writeFileSync(
    files["nornir-hosts"],
    [
      "---",
      "nr-1:",
      "  hostname: 10.8.0.1",
      "  groups: [core]",
      "  password: NornirHostPass",
      "  data:",
      "    owner: neteng",
      "nr-2:",
      "  hostname: 10.8.0.2",
      "  port: 2201",
      "broken:",
      "  platform: eos",
      "spaced:",
      "  hostname: 10.8.0.3 10.8.0.4",
      "",
    ].join("\n"),
  );
  writeFileSync(
    files["nornir-groups"],
    ["core:", "  port: 830", "  data:", "    layer: core", ""].join("\n"),
  );
  writeFileSync(
    files["nornir-defaults"],
    [
      "platform: ios",
      "username: automation",
      "password: NornirDefaultPass",
      "",
    ].join("\n"),
  );
  const nr1 = join(workspace, "Europe", "nr-1.yaml");
  const nr2 = join(workspace, "Europe", "nr-2.yaml");

  const outcomes = () =>
    evaluate(`[...document.querySelectorAll("${dialog} [data-preview-host]")].map(
      (row) => row.dataset.previewHost + ":" + row.dataset.outcome,
    ).join(" ")`);
  const counts = () =>
    evaluate(`[...document.querySelectorAll("${dialog} [data-report]")].map(
      (section) => section.dataset.report + "=" + section.dataset.count,
    ).join(" ")`);
  // Opened from the Hosts view's add control (the target then chosen), or
  // from the Europe folder's context menu (`fromMenu`), which targets it.
  const preview = async (fromMenu = false) => {
    if (fromMenu) {
      await mouseClick(
        evaluate,
        'nav button[data-item=folder][data-path="Europe"]',
        { button: "right" },
      );
      await until("the folder's context menu", () =>
        exists("[role=menu] [data-menu=import-nornir]"),
      );
      await clickOn("[role=menu] [data-menu=import-nornir]");
    } else {
      await clickOn("[data-add-menu]");
      await clickOn("[data-add-entries] [data-open-nornir-import]");
    }
    await until("the Nornir import tab", () => atStep("files"));
    if (
      !(await exists(
        ".slot.view[data-view-slot=nornir-import][data-view-active]",
      ))
    )
      fail("the Nornir import tab is not the active pane's shown tab");
    if (!(await exists("nav [data-host]")))
      fail("the tree is not in view beside the Nornir import tab");
    if (fromMenu) {
      const target = await evaluate(
        `document.querySelector("${dialog} select[name=nornir-target]").value`,
      );
      if (target !== "Europe")
        fail(`the Nornir import opened on Europe targets ${json(target)}`);
    } else {
      await evaluate(`(() => {
        const target = document.querySelector("${dialog} select[name=nornir-target]");
        target.value = "Europe";
        target.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
    }
    await fillForm(files, `${dialog} form`);
    await until("the Nornir preview", () => atStep("preview"));
  };
  const runImport = async () => {
    await clickOn(`${dialog} [data-nornir=import]`);
    await until("the Nornir report", () => atStep("report"));
  };
  const close = async () => {
    await clickOn(`${dialog} [data-nornir=close]`);
    await until(
      "the Nornir import tab closed",
      async () => !(await exists(dialog)),
    );
  };

  // The preview: each host's fate, the passwords left out, nothing written.
  await preview();
  const expected = "nr-1:create nr-2:create broken:fail spaced:fail";
  await until(
    `the Nornir preview ${expected}`,
    async () => (await outcomes()) === expected,
  );
  for (const skipped of ["host nr-1: password", "defaults: password"]) {
    if (
      !(await exists(`${dialog} [data-preview-skipped-entry="${skipped}"]`))
    ) {
      fail(`the preview does not list ${skipped} as not imported`);
    }
  }
  if (existsSync(nr1)) fail("the Nornir preview wrote a host");
  await screenshot("nornir-preview");
  step(
    "a Nornir inventory's preview lists every host and the passwords left out",
  );

  // Importing: inherited values, tags and custom fields; no password.
  await runImport();
  const first = "created=2 updated=0 skipped=3 failed=2";
  await until(`the report ${first}`, async () => (await counts()) === first);
  // A hostname with a space in it, refused as New host refuses it (#131).
  if (
    !(await text(`${dialog} [data-report=failed]`)).includes(
      "the address has a space in it (10.8.0.3 10.8.0.4)",
    )
  )
    fail("the Nornir report does not say the spaced hostname was refused");
  if (existsSync(join(workspace, "Europe", "spaced.yaml")))
    fail("the host with a space in its hostname was imported");
  await screenshot("nornir-report");
  const nr1Text = readFileSync(nr1, "utf8");
  const expectedNr1 =
    "address: 10.8.0.1\nport: 830\nplatform: ios\ntags:\n- core\ncustom:\n  owner: neteng\n  layer: core\n";
  if (nr1Text !== expectedNr1) fail(`nr-1.yaml holds ${json(nr1Text)}`);
  const nr2Text = readFileSync(nr2, "utf8");
  if (nr2Text !== "address: 10.8.0.2\nport: 2201\nplatform: ios\n") {
    fail(`nr-2.yaml holds ${json(nr2Text)}`);
  }
  for (const secret of ["NornirHostPass", "NornirDefaultPass", "automation"]) {
    if (nr1Text.includes(secret) || nr2Text.includes(secret)) {
      fail(`${secret} was written to the workspace`);
    }
  }
  await until("an imported Nornir host in the tree beside the tab", () =>
    exists('nav [data-host="Europe/nr-1.yaml"]'),
  );
  if (!(await atStep("report"))) fail("the Nornir import tab left its report");
  await close();
  step(
    "importing writes inherited values, group tags and data fields, never passwords, the tree updating beside the tab",
  );

  // Again, from the folder's context menu: both hosts exist now, nothing is
  // confirmed, nothing is written.
  writeFileSync(nr2, "address: 10.8.0.2\ndescription: edited by hand\n");
  const nr2Before = readFileSync(nr2, "utf8");
  await preview(true);
  await until(
    "both Nornir hosts existing",
    async () =>
      (await outcomes()) === "nr-1:exists nr-2:exists broken:fail spaced:fail",
  );
  // Nothing new and nothing ticked: "Import 0 hosts" is off (#131).
  const importButton = `document.querySelector("${dialog} [data-nornir=import]")`;
  await until("Import 0 hosts, disabled", () =>
    evaluate(
      `${importButton}.disabled && ${importButton}.textContent.replace(/\\s+/g, " ").includes("Import 0 hosts")`,
    ),
  );
  if (readFileSync(nr1, "utf8") !== expectedNr1)
    fail("nr-1.yaml was overwritten");
  if (readFileSync(nr2, "utf8") !== nr2Before)
    fail("nr-2.yaml was overwritten");
  await clickOn(`${dialog} [data-nornir=cancel]`);
  await until(
    "the Nornir import tab closed",
    async () => !(await exists(dialog)),
  );
  step("a Nornir re-import with nothing new or ticked offers no import");
}

/**
 * An Ansible inventory read on the Nornir import's path, with its groups
 * kept as folders (#144): the source chosen, the one file, the folders the
 * preview lists, and the host written in the folder of its group.
 */
export async function ansibleImport({
  evaluate,
  fillForm,
  text,
  screenshot,
  step,
}) {
  const json = (value) => JSON.stringify(value);
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const dialog = ".slot.view [data-view=nornir-import]";
  const atStep = (name) => exists(`${dialog}[data-step=${name}]`);
  const inventory = join(userData, "ansible-inventory.ini");
  writeFileSync(
    inventory,
    [
      "[ans-core]",
      "ans-r1 ansible_host=10.9.0.1 ansible_port=2203",
      "",
      "[ans-site:children]",
      "ans-core",
      "",
    ].join("\n"),
  );
  await clickOn("[data-add-menu]");
  await clickOn("[data-add-entries] [data-open-nornir-import]");
  await until("the Nornir import tab for Ansible", () => atStep("files"));
  await evaluate(`(() => {
    const set = (name, value) => {
      const select = document.querySelector("${dialog} select[name=" + name + "]");
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    };
    set("nornir-source", "true");
    set("nornir-target", "");
  })()`);
  await until("the single Ansible file input", async () => {
    const inputs = await evaluate(
      `[...document.querySelectorAll("${dialog} input[name^=nornir-]")].map((input) => input.name).join(" ")`,
    );
    return (
      inputs.split(" ").includes("nornir-hosts") &&
      !inputs.includes("nornir-groups")
    );
  });
  await clickOn(`${dialog} input[name=nornir-group-folders]`);
  await fillForm({ "nornir-hosts": inventory }, `${dialog} form`);
  await until("the Ansible preview", () => atStep("preview"));
  const rows = await evaluate(
    `[...document.querySelectorAll("${dialog} [data-preview-host]")].map((row) => row.dataset.previewHost + ":" + row.dataset.outcome).join(" ")`,
  );
  if (rows !== "ans-r1:create") fail(`the Ansible preview rows ${json(rows)}`);
  const folders = await evaluate(
    `(document.querySelector("${dialog} [data-preview-folders]") || {}).textContent || ""`,
  );
  if (!folders.includes("ans-site, ans-site/ans-core"))
    fail(`the preview's new folders ${json(folders)}`);
  await screenshot("ansible-preview");
  await clickOn(`${dialog} [data-nornir=import]`);
  await until("the Ansible report", () => atStep("report"));
  const host = readFileSync(
    join(workspace, "ans-site", "ans-core", "ans-r1.yaml"),
    "utf8",
  );
  const wanted = `address: 10.9.0.1\nport: 2203\ntags:\n- ans-core\n- ans-site\n`;
  if (host !== wanted) fail(`ans-r1.yaml holds ${json(host)}`);
  rmSync(join(workspace, "ans-site"), { recursive: true });
  await clickOn(`${dialog} [data-nornir=close]`);
  await until(
    "the Ansible import tab closed",
    async () => !(await exists(dialog)),
  );
  step(
    "an Ansible INI inventory is read on the Nornir import's path, its groups kept as folders and its host written in the folder of its group",
  );
}
