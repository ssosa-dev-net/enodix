// Areas of the end-to-end smoke test (scripts/smoke.mjs). Logins: credential profiles, the agent, keyboard-interactive, quick connect's
// other ways in, legacy crypto and an administrator's policy.

import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join } from "node:path";
import {
  BANNER_PORT,
  CREDENTIALS,
  CTRL,
  HOST_EDITOR,
  JOB_TAB,
  OLD_DEVICE_PORT,
  ONE_TIME_CODE,
  OTP_USERNAME,
  PASSWORD,
  PREFERENCES,
  SHOWN_SESSION,
  SSH_PORT,
  TELNET_PORT,
  USERNAME,
  appData,
  checkContrast,
  checkHeaderLine,
  chooseEntry,
  closeHostEditor,
  closePreferences,
  encryptedKey,
  expandFolder,
  fail,
  invokeShell,
  mouseClick,
  newProfile,
  openHostEditor,
  openPreferences,
  openProfiles,
  openRoot,
  openScriptJob,
  paletteChoose,
  policyFile,
  pressKey,
  reachable,
  secretManagerStandIn,
  sessionAction,
  showDetails,
  showSideView,
  until,
  userData,
  workspace,
} from "./helpers.mjs";

const KEY_PASSPHRASE = "key phrase";

/** A credential profile is created in the Credentials view and assigned to
 * a host, which then connects without a prompt; a profile the workspace
 * names but nobody set up is asked for, saved and used; no secret reaches
 * a file. The app runs with its in-memory credential store, so the
 * keychain is never touched. */
export async function credentialProfiles({
  evaluate,
  text,
  click,
  type,
  fillForm,
  changeField,
  doubleClick,
  status,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const clickOn = (selector) => mouseClick(evaluate, selector);
  const hostRow = 'nav [data-host="Lab/smoke-r1.yaml"]';
  const hostFile = join(workspace, "Lab", "smoke-r1.yaml");
  const profilesDialog = CREDENTIALS;
  const profileRow = (name) => `${profilesDialog} [data-profile="${name}"]`;
  const connected = async () => {
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the shell prompt", async () =>
      (await screen()).includes("test-ssh$"),
    );
  };
  // Every file of the workspace and the app's data folder, for secrets.
  const everyFile = () =>
    [workspace, appData]
      .flatMap((root) =>
        readdirSync(root, { recursive: true, withFileTypes: true })
          .filter((entry) => entry.isFile())
          .map((entry) => join(entry.parentPath, entry.name)),
      )
      .map((path) => readFileSync(path, "utf8"))
      .join("\n");

  // With no profiles, the Credentials view says what one is and offers
  // the first, which is created there.
  await openProfiles(evaluate);
  const empty = await until("the empty Credentials view", () =>
    text(`${profilesDialog} [data-profiles-empty]`),
  );
  if (!/credential profile is a login/.test(empty))
    fail(`the empty Credentials view: ${empty}`);
  await clickOn(`${profilesDialog} [data-profile-first]`);
  await until("the profile form", () =>
    exists(`${profilesDialog} [name=profile-name]`),
  );
  await fillForm(
    {
      "profile-name": "lab-login",
      "profile-username": USERNAME,
      "profile-password": PASSWORD,
      "profile-enable": "en4ble-s3cret",
    },
    `${profilesDialog} form`,
  );
  // The first password: where it should be kept is asked, once (#509). The
  // profiles saved after this one are listed without the question.
  const whereKept = await until("where logins should be kept", () =>
    text(`${profilesDialog} [data-vault-offer=ask]`),
  );
  if (!/keychain/.test(whereKept) || !/master password/.test(whereKept))
    fail(`the question where logins are kept: ${whereKept}`);
  await checkContrast(evaluate, "where logins should be kept");
  await screenshot("where-logins-are-kept");
  await clickOn(`${profilesDialog} [data-vault-offer-action=keychain]`);
  await until("the new profile listed", async () =>
    (await text(profileRow("lab-login"))).includes(
      `${USERNAME}, password, enable secret`,
    ),
  );
  if (await exists(`${profilesDialog} [data-profiles-empty]`))
    fail("the empty state stayed after the first profile");
  // The list says how a host uses one (#116).
  if (
    !(await text(`${profilesDialog} [data-profiles-use]`)).includes(
      "Credential profile setting",
    )
  ) {
    fail("the profiles list does not say how a host uses a profile");
  }
  if (await exists("[data-dialog=profiles]")) fail("a profiles dialog is left");
  await screenshot("profiles");
  await showSideView(evaluate, "hosts");
  step("the first credential profile was created in the Credentials view");

  // Assigned to a host, the profile logs in without a prompt.
  await until("the host in the tree", () => exists(hostRow));
  await clickOn(hostRow);
  await showDetails(evaluate);
  await until("the host's side panel", async () =>
    (await text(".side h2")).includes("smoke-r1"),
  );
  // The setting says what goes in it (#116).
  await openHostEditor(evaluate);
  if (
    !(
      await text(`${HOST_EDITOR} [data-setting-note=credential_profile]`)
    ).includes("a profile in the Credentials view, or a new name")
  ) {
    fail("the Credential profile setting does not say what it takes");
  }
  await closeHostEditor(evaluate);
  await changeField("[name=setting-credential_profile]", "lab-login");
  await until("the profile's name in the host file", () =>
    readFileSync(hostFile, "utf8").includes("credential_profile: lab-login\n"),
  );
  await doubleClick(hostRow);
  await connected();
  if (
    !(await text(`${SHOWN_SESSION} .session header`)).includes(
      `${USERNAME}@smoke-r1`,
    )
  ) {
    fail(`the session is not titled with the profile's username`);
  }
  if (await exists("input[name=password]")) fail("a password was asked for");
  step("a host with a profile connected without a prompt");

  // A wrong password in the profile fails with what to check; corrected in
  // the Credentials view, Enter reconnects with the corrected one (#130).
  const editPassword = async (password) => {
    await openProfiles(evaluate);
    await clickOn(`${profileRow("lab-login")} [data-profile-edit]`);
    await until("the edit form", () =>
      exists(`${profilesDialog} [name=profile-password]`),
    );
    await fillForm({ "profile-password": password }, `${profilesDialog} form`);
    await until("the profile saved", () =>
      exists(`${profilesDialog}[data-mode=list] [data-profile="lab-login"]`),
    );
  };
  const pressEnter = async () => {
    await evaluate(
      `document.querySelector('${SHOWN_SESSION} .xterm textarea').focus()`,
    );
    await type("\r");
  };
  await sessionAction(evaluate, "disconnect");
  await until("the session closed", async () =>
    (await status()).startsWith("Closed"),
  );
  await editPassword("not the password");
  await pressEnter();
  await until(
    "the profile's wrong password refused",
    async () => (await status()) === "Closed: authentication failed",
  );
  const endedBar = `${SHOWN_SESSION} [data-session-ended]`;
  await until("its advice", async () =>
    (await text(`${endedBar} [data-session-advice]`)).includes(
      "change them in the Credentials view, then reconnect",
    ),
  );
  if (!(await text(endedBar)).includes("Press Enter to reconnect.")) {
    fail(`the failure's bar says: ${await text(endedBar)}`);
  }
  await editPassword(PASSWORD);
  await pressEnter();
  await connected();
  await screenshot("reconnected-with-corrected-profile");
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);
  step(
    "a profile's password corrected in the Credentials view was used by Enter's reconnect",
  );

  // A pulled change gives the host another address (#93): Enter's
  // reconnect asks in the pane before the stored password goes there, and
  // Stop sends nothing; a double-click asks the same in the connect view,
  // and "Send it there" keeps the new address and connects there. The test
  // server listens on 127.0.0.1 only, so the new address (127.0.0.2) is
  // one nothing answers at: the try fails, and the move back is confirmed
  // the same way and connects.
  const hostLogin = async () =>
    invokeShell(evaluate, "host_login", {
      workspace: await openRoot(evaluate),
      id: "Lab/smoke-r1.yaml",
      protocol: null,
    });
  const loginKind = async () => (await hostLogin())?.kind;
  const moveHost = async (from, to) => {
    writeFileSync(
      hostFile,
      readFileSync(hostFile, "utf8").replace(
        `address: ${from}\n`,
        `address: ${to}\n`,
      ),
    );
    await until(
      `the move to ${to} seen`,
      async () => (await loginKind()) === "moved",
    );
  };
  const addressCheck = (where) => `${where} [data-address-check]`;
  await sessionAction(evaluate, "disconnect");
  await until("the session closed again", async () =>
    (await status()).startsWith("Closed"),
  );
  await moveHost("127.0.0.1", "127.0.0.2");
  // The bottom notice lists it among the logins waiting (#343).
  await until("the bottom notice of waiting logins", () =>
    exists("[data-logins-waiting]"),
  );
  await clickOn("[data-logins-waiting-action=review]");
  await until("the waiting login in the bottom notice", () =>
    exists('[data-logins-waiting-change="Lab/smoke-r1.yaml"]'),
  );
  // Not now: it stays out of the way until the list changes.
  await clickOn("[data-logins-waiting-action=dismiss]");
  await until(
    "the bottom notice of waiting logins dismissed",
    async () => !(await exists("[data-logins-waiting]")),
  );
  await pressEnter();
  const asked = await until("the address question in the pane", () =>
    text(addressCheck(SHOWN_SESSION)),
  );
  if (
    !asked.includes(
      `smoke-r1 was 127.0.0.1 port ${SSH_PORT} and is now 127.0.0.2 port ${SSH_PORT}`,
    )
  ) {
    fail(`the address question says: ${asked}`);
  }
  await screenshot("address-changed");
  await clickOn(`${addressCheck(SHOWN_SESSION)} [data-address-check=stop]`);
  await until(
    "the question gone",
    async () => !(await exists(addressCheck(SHOWN_SESSION))),
  );
  if (!(await status()).startsWith("Closed")) {
    fail(`after Stop the session is ${await status()}`);
  }
  if ((await loginKind()) !== "moved") fail("Stop kept the new address");
  await showSideView(evaluate, "hosts");
  await doubleClick(hostRow);
  await until("the address question in the connect view", () =>
    exists(addressCheck(".slot.connect")),
  );
  await clickOn(`${addressCheck(".slot.connect")} [data-address-check=go]`);
  // Kept before connecting; nothing answers there.
  await until(
    "the new address kept",
    async () => (await loginKind()) === "profile",
  );
  await until("the try at 127.0.0.2 ended", async () =>
    (await status()).startsWith("Closed"),
  );
  // Back where it was, confirmed the same way, for the steps after.
  await moveHost("127.0.0.2", "127.0.0.1");
  await doubleClick(hostRow);
  await until("the address question again", () =>
    exists(addressCheck(".slot.connect")),
  );
  await clickOn(`${addressCheck(".slot.connect")} [data-address-check=go]`);
  await connected();
  await until(
    "the bottom notice of waiting logins gone",
    async () => !(await exists("[data-logins-waiting]")),
  );
  await showDetails(evaluate);
  step(
    "a host's changed address was asked about before its stored password went there, in the session and in the connect view",
  );

  // A profile the workspace names but this computer lacks is asked for by
  // name, saved, and used.
  await sessionAction(evaluate, "disconnect");
  await changeField("[name=setting-credential_profile]", "team-login");
  await until("the new profile name in the host file", () =>
    readFileSync(hostFile, "utf8").includes("credential_profile: team-login\n"),
  );
  await doubleClick(hostRow);
  await until("the missing profile named", async () =>
    (await text("main .notice")).includes("team-login"),
  );
  await screenshot("profile-not-set-up");
  await fillForm(
    { "profile-username": USERNAME, "profile-password": PASSWORD },
    "main form.profile",
  );
  await connected();
  step("a profile that was not set up was asked for by name, saved and used");

  // Profiles are edited, renamed and deleted in the Credentials view; a
  // profile the workspace names that is no longer stored shows as missing.
  await sessionAction(evaluate, "disconnect");
  await openProfiles(evaluate);
  await until(
    "both profiles listed",
    async () =>
      (await exists(profileRow("lab-login"))) &&
      (await exists(profileRow("team-login"))),
  );
  if (await exists(`${profilesDialog} [data-profile-missing]`))
    fail("a stored profile is marked missing");
  await clickOn(`${profileRow("lab-login")} [data-profile-edit]`);
  await until("the edit form", () =>
    evaluate(
      `document.querySelector("${profilesDialog} [name=profile-username]")?.value === ${JSON.stringify(USERNAME)}`,
    ),
  );
  await fillForm({ "profile-username": "operator" }, `${profilesDialog} form`);
  await until("the edited username listed", async () =>
    (await text(profileRow("lab-login"))).includes("operator, password"),
  );
  // Renamed, the workspace's name for it is missing; renamed back, not.
  const rename = async (from, to) => {
    await clickOn(`${profileRow(from)} [data-profile-edit]`);
    await until("the edit form", () =>
      exists(`${profilesDialog} [name=profile-name]`),
    );
    await fillForm({ "profile-name": to }, `${profilesDialog} form`);
    await until(`${to} listed`, () =>
      exists(
        `${profilesDialog}[data-mode=list] [data-profile="${to}"]:not([data-profile-missing])`,
      ),
    );
  };
  await rename("team-login", "team-renamed");
  await until("the old name shown as missing", () =>
    exists(`${profileRow("team-login")}[data-profile-missing]`),
  );
  await rename("team-renamed", "team-login");
  if (await exists(profileRow("team-renamed")))
    fail("the renamed profile kept its other name");
  await clickOn(`${profileRow("team-login")} [data-profile-delete]`);
  await until("the delete confirmation", async () =>
    (
      await text(`${profilesDialog} [data-credentials-confirm=profile]`)
    ).includes("Delete team-login"),
  );
  await clickOn(`${profilesDialog} [data-profile-action=delete]`);
  await until("the deleted profile shown as missing", async () =>
    (await text(`${profileRow("team-login")}[data-profile-missing]`)).includes(
      "not set up",
    ),
  );
  step(
    "a profile was edited, renamed and another deleted in the Credentials view",
  );

  // Named secrets: added, value replaced, refused twice by name, deleted;
  // the dialog shows names only, and a profile of the same name is kept
  // apart.
  const secretForm = `${profilesDialog} form[data-secret-form]`;
  const secretRow = (name) => `${profilesDialog} [data-secret="${name}"]`;
  const secretValues = ["t0ken-v4lue", "r0tated-v4lue"];
  // Neither the page's markup nor any field's value holds a secret value.
  const valueShown = () =>
    evaluate(`(() => {
      const values = ${JSON.stringify(secretValues)};
      const page = document.documentElement.outerHTML;
      const fields = [...document.querySelectorAll("input, textarea")].map((i) => i.value);
      return values.some((v) => page.includes(v) || fields.includes(v));
    })()`);
  await clickOn(`${profilesDialog} [data-secret-new]`);
  await until("the secret form", () =>
    exists(`${secretForm} [name=secret-name]`),
  );
  await fillForm(
    { "secret-name": "lab-login", "secret-value": secretValues[0] },
    secretForm,
  );
  await until("the new secret listed", () => exists(secretRow("lab-login")));
  if (!(await exists(profileRow("lab-login")))) {
    fail("adding a secret named like a profile changed the profile");
  }
  if (await valueShown()) fail("a secret's value is shown after saving");
  await clickOn(`${secretRow("lab-login")} [data-secret-replace]`);
  await until(
    "the replace form",
    async () =>
      (await exists(`${secretForm} [name=secret-value]`)) &&
      !(await exists(`${secretForm} [name=secret-name]`)),
  );
  await fillForm({ "secret-value": secretValues[1] }, secretForm);
  await until(
    "the secret list again",
    async () =>
      !(await exists(secretForm)) && (await exists(secretRow("lab-login"))),
  );
  if (await valueShown()) fail("a replaced secret's value is shown");
  await clickOn(`${profilesDialog} [data-secret-new]`);
  await until("the secret form", () =>
    exists(`${secretForm} [name=secret-name]`),
  );
  await fillForm(
    { "secret-name": "LAB-LOGIN", "secret-value": "x" },
    secretForm,
  );
  await until("the duplicate name refused", async () =>
    (await text(`${profilesDialog} [data-secret-error]`)).includes(
      "already exists",
    ),
  );
  await clickOn(`${secretForm} [data-secret-action=cancel]`);
  // A proxy login (#344): marked when added, the list says so; unmarked
  // in the list, it no longer is; deleted after.
  await clickOn(`${profilesDialog} [data-secret-new]`);
  await until("the secret form", () =>
    exists(`${secretForm} [name=secret-proxy-login]`),
  );
  await clickOn(`${secretForm} [name=secret-proxy-login]`);
  await fillForm(
    { "secret-name": "smoke-proxy", "secret-value": "smoke:proxy-pw" },
    secretForm,
  );
  await until("the proxy login listed as one", () =>
    exists(`${secretRow("smoke-proxy")}[data-secret-proxy-login=true]`),
  );
  await clickOn(`${secretRow("smoke-proxy")} [data-secret-proxy-toggle]`);
  await until("the proxy login unmarked", () =>
    exists(`${secretRow("smoke-proxy")}[data-secret-proxy-login=false]`),
  );
  await clickOn(`${secretRow("smoke-proxy")} [data-secret-delete]`);
  await until("the secret delete confirmation", () =>
    exists(`${profilesDialog} [data-secret-action=delete]`),
  );
  await clickOn(`${profilesDialog} [data-secret-action=delete]`);
  await until(
    "the proxy login gone",
    // Back in the list: it is not drawn while the question is shown.
    async () =>
      (await exists(`${profilesDialog} [data-secrets]`)) &&
      !(await exists(secretRow("smoke-proxy"))),
  );
  await screenshot("secrets");
  await clickOn(`${secretRow("lab-login")} [data-secret-delete]`);
  await until("the secret delete confirmation", () =>
    exists(`${profilesDialog} [data-secret-action=delete]`),
  );
  await clickOn(`${profilesDialog} [data-secret-action=delete]`);
  await until(
    "the secret gone",
    async () =>
      (await exists(`${profilesDialog} [data-secrets]`)) &&
      !(await exists(secretRow("lab-login"))),
  );
  if (!(await exists(profileRow("lab-login")))) {
    fail("deleting a secret named like a profile deleted the profile");
  }
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);
  step(
    "a named secret was added, replaced and deleted; only its name shown; a proxy login marked and unmarked",
  );

  for (const secret of [
    PASSWORD,
    "en4ble-s3cret",
    "proxy-pw",
    ...secretValues,
  ]) {
    if (everyFile().includes(secret)) fail(`a secret was written to a file`);
  }
  step("no secret was written to the workspace or the app's data folder");

  // Back as it was, for the inventory edits that follow.
  await changeField("[name=setting-credential_profile]", "");
  await until(
    "the profile cleared from the host file",
    () => !readFileSync(hostFile, "utf8").includes("credential_profile"),
  );
}

/** Quick connect's other ways in (#132): the agent, a key file and legacy
 * crypto over SSH, and telnet; a jump host picked from the open workspace;
 * and "Save as host" writing what a quick session used, with no secret.
 * (A key whose passphrase was kept earlier logs in without asking: the
 * passphrase question itself is checked in agentAndKeyboardInteractive.) */
export async function quickConnectModes({
  evaluate,
  text,
  click,
  hostKeyCheck,
  decideHostKey,
  status,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const form = (selector) => `form:has(${selector})`;
  const set = (name, value, event = "input") =>
    evaluate(`(() => {
      const field = document.querySelector("[name=${name}]");
      field.value = ${JSON.stringify(value)};
      field.dispatchEvent(new Event(${JSON.stringify(event)}, { bubbles: true }));
    })()`);
  const submit = (selector) =>
    evaluate(
      `document.querySelector(${JSON.stringify(selector)}).requestSubmit()`,
    );
  const newConnection = async () => {
    await sessionAction(evaluate, "disconnect", SHOWN_SESSION, 0).catch(
      () => {},
    );
    // The button may not be there yet while the tab closes: click until the
    // form shows.
    await until("the quick-connect form", async () => {
      if (await exists("[data-quick-mode]")) return true;
      await click("New connection").catch(() => {});
      return false;
    });
  };
  // A host key not met before is trusted once.
  const answerHostKey = async () => {
    if (await exists("[data-host-key]")) {
      await hostKeyCheck(
        (await exists("[data-host-key=first-use]")) ? "first-use" : "changed",
      );
      await decideHostKey("trustOnce");
    }
  };
  const connected = async (prompt) => {
    await until("connected, or the host key asked", async () => {
      await answerHostKey();
      return (await status()) === "Connected";
    });
    await until(`the prompt ${prompt}`, async () =>
      (await screen()).includes(prompt),
    );
  };
  const sshForm = async (port, fields) => {
    await set("host", "127.0.0.1");
    await set("port", String(port));
    await set("username", USERNAME);
    for (const [name, value, event] of fields) await set(name, value, event);
  };

  // The agent: the test server's, through SSH_AUTH_SOCK; no password field.
  await newConnection();
  await sshForm(SSH_PORT, [["login", "agent", "change"]]);
  if ((await exists("[name=password]")) || (await exists("[name=key-file]"))) {
    fail("quick connect asks for a password or a key beside the agent");
  }
  await screenshot("quick-connect-agent");
  await submit(form("[name=login]"));
  await connected("test-ssh$");
  step("quick connect logged in with the SSH agent");

  // A key file (its passphrase asked, or remembered from an earlier step).
  await newConnection();
  await sshForm(SSH_PORT, [
    ["login", "key", "change"],
    ["key-file", encryptedKey],
  ]);
  await submit(form("[name=login]"));
  let asked = false;
  await until("the key's login", async () => {
    await answerHostKey();
    const card = "[data-login-prompt][data-passphrase-prompt]";
    if (!asked && (await exists(card))) {
      asked = true;
      // The app's own question, in the app's frame (#345).
      if (
        !(await exists(`${card}[data-app-question]`)) ||
        (await exists(`${card} [data-login-asker]`))
      )
        fail("the key's passphrase question is not framed as the app's");
      await evaluate(`(() => {
        const card = document.querySelector(${JSON.stringify(card)});
        const input = card.querySelector("input[name=answer-0]");
        input.value = ${JSON.stringify(KEY_PASSPHRASE)};
        input.dispatchEvent(new Event("input", { bubbles: true }));
        card.requestSubmit();
      })()`);
    }
    return (await status()) === "Connected";
  });
  step("quick connect logged in with a key file");

  // Legacy crypto: the old device refuses without the tick and takes it with.
  await newConnection();
  await sshForm(OLD_DEVICE_PORT, [["password", PASSWORD]]);
  await submit(form("[name=login]"));
  await until("the old device's refusal", async () => {
    await answerHostKey();
    return (await status()).startsWith("Closed");
  });
  await newConnection();
  await sshForm(OLD_DEVICE_PORT, [["password", PASSWORD]]);
  await evaluate(`document.querySelector("[name=legacy-crypto]").click()`);
  await submit(form("[name=login]"));
  await until("connected to the old device", async () => {
    await answerHostKey();
    return (await status()) === "Connected";
  });
  step(
    "legacy crypto in quick connect reached a device that offers only old algorithms",
  );

  // Telnet: host and port, then the device's own login in the terminal.
  await newConnection();
  await evaluate(`document.querySelector("[data-quick-mode=telnet]").click()`);
  await until("the telnet form", () => exists("[data-quick-telnet]"));
  await set("telnet-host", "127.0.0.1");
  await set("telnet-port", String(TELNET_PORT));
  await screenshot("quick-connect-telnet");
  await submit("[data-quick-telnet]");
  await until("the telnet device's login prompt", async () =>
    (await screen()).includes("Username:"),
  );
  if (!(await exists(`${SHOWN_SESSION} [data-unencrypted]`))) {
    fail("the quick telnet session is not marked unencrypted");
  }
  step("quick connect opened a telnet session");

  // A jump host from the workspace: the test server is its own bastion.
  const bastion = join(workspace, "Lab", "quick-bastion.yaml");
  writeFileSync(
    bastion,
    `name: quick-bastion\naddress: 127.0.0.1\nport: ${SSH_PORT}\n`,
  );
  await newConnection();
  await until("the bastion in the jump host choice", () =>
    exists("[name=jump-host] option[value='Lab/quick-bastion.yaml']"),
  );
  await sshForm(SSH_PORT, [
    ["password", PASSWORD],
    ["jump-host", "Lab/quick-bastion.yaml", "change"],
  ]);
  await submit(form("[name=login]"));
  // The bastion has no profile: it asks for its login, then the device is
  // reached through it.
  let loggedIn = false;
  await until("through the jump host", async () => {
    await answerHostKey();
    if (
      !loggedIn &&
      (await exists("[data-login-prompt]:not([data-passphrase-prompt])"))
    ) {
      loggedIn = true;
      await evaluate(`(() => {
        const card = document.querySelector("[data-login-prompt]");
        [...card.querySelectorAll("input")].forEach((input, index) => {
          input.value = index === 0 ? ${JSON.stringify(USERNAME)} : ${JSON.stringify(PASSWORD)};
          input.dispatchEvent(new Event("input", { bubbles: true }));
        });
        card.requestSubmit();
      })()`);
    }
    return (await status()) === "Connected";
  });
  // The header says it goes over a shared connection, the status line
  // counts it (#125).
  const sharedMark = `${SHOWN_SESSION} [data-session-shared-jump="Lab/quick-bastion.yaml"]`;
  await until("the header's shared connection", () => exists(sharedMark));
  await until("the status line's shared connection", () =>
    exists('[data-status-line] [data-status-shared-jumps="1"]'),
  );
  await screenshot("quick-connect-jump-host");

  // Save as host…: what the session used, and no secret.
  await sessionAction(evaluate, "save-as-host");
  await until("the Save as host dialog", () =>
    exists("[role=dialog] [name=address]"),
  );
  if (!(await text("[role=dialog]")).includes("no password is stored")) {
    fail("the dialog does not say no password is stored");
  }
  await set("name", "saved-from-quick");
  await submit("[role=dialog] form");
  // In the folder selected in the tree, whichever an earlier step left.
  const places = [workspace, join(workspace, "Lab")].map((folder) =>
    join(folder, "saved-from-quick.yaml"),
  );
  // The host file is written once, whole (#409): once it is there, it
  // holds everything.
  const saved = await until("the saved host's file", () =>
    places.find((file) => existsSync(file)),
  );
  const written = readFileSync(saved, "utf8");
  if (
    !written.includes("jump_host: Lab/quick-bastion.yaml") ||
    !written.includes("address: 127.0.0.1") ||
    written.includes(PASSWORD)
  ) {
    fail(`the host saved from a quick session reads: ${written}`);
  }
  step(
    "Save as host wrote the quick session's host (jump host included, no password)",
  );
  rmSync(saved, { force: true });

  // Again through the jump host, the first session closed: over the
  // connection that was kept, with no login to answer (#125).
  await newConnection();
  await sshForm(SSH_PORT, [
    ["password", PASSWORD],
    ["jump-host", "Lab/quick-bastion.yaml", "change"],
  ]);
  await submit(form("[name=login]"));
  await until("through the jump host again", async () => {
    await answerHostKey();
    if (await exists("[data-login-prompt]"))
      fail("the jump host's login was asked again over a kept connection");
    return (await status()) === "Connected";
  });
  await until("the header's shared connection", () => exists(sharedMark));
  step(
    "a second session through a jump host used the first one's login, and its header says so",
  );

  // Close shared connections: asked first, naming what ends.
  await pressKey(evaluate, "k", "KeyK", CTRL);
  await until("the palette", () => exists("input[name=palette-query]"));
  await paletteChoose(
    evaluate,
    "close shared",
    '[data-palette-command="close-shared-jumps"]',
  );
  await until("the question before closing", () =>
    exists("[data-confirm-close-jumps] [data-close-jumps=close]"),
  );
  const asks = await text("[data-confirm-close-jumps]");
  if (
    !asks.includes("Lab/quick-bastion.yaml") ||
    !asks.includes("will be disconnected")
  )
    fail(`the question before closing shared connections reads: ${asks}`);
  await screenshot("close-shared-connections");
  await mouseClick(evaluate, "[data-close-jumps=close]");
  await until("the session over it closed", async () =>
    (await status()).startsWith("Closed"),
  );
  await until(
    "no shared connection in the status line",
    async () => !(await exists("[data-status-shared-jumps]")),
  );
  step(
    "Close shared connections asked first, then ended the session that went over it",
  );
  rmSync(bastion, { force: true });
  await sessionAction(evaluate, "disconnect", SHOWN_SESSION, 0).catch(() => {});
}

/** A one-time code the server asks for is shown and answered; a profile
 * that uses the SSH agent (the test server's, through SSH_AUTH_SOCK) logs
 * in with it; when the agent has no key the server accepts, the user is
 * told and logs in with a password instead. */
export async function agentAndKeyboardInteractive({
  evaluate,
  text,
  click,
  fillForm,
  changeField,
  doubleClick,
  status,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const hostRow = 'nav [data-host="Lab/smoke-r1.yaml"]';
  const hostFile = join(workspace, "Lab", "smoke-r1.yaml");
  const profilesDialog = CREDENTIALS;
  const loginPrompt = "[data-login-prompt]";
  const connected = async () => {
    await until(
      "the Connected status",
      async () => (await status()) === "Connected",
    );
    await until("the shell prompt", async () =>
      (await screen()).includes("test-ssh$"),
    );
  };
  const useProfile = async (name) => {
    await changeField("[name=setting-credential_profile]", name);
    await until(`${name} in the host file`, () =>
      readFileSync(hostFile, "utf8").includes(`credential_profile: ${name}
`),
    );
  };

  // Keyboard-interactive: after the password, the server asks for a code,
  // which the user is shown and answers.
  await sessionAction(evaluate, "disconnect", SHOWN_SESSION, 0).catch(() => {});
  await click("New connection").catch(() => {});
  await until("the quick-connect form", () => exists("input[name=host]"));
  await fillForm(
    {
      host: "127.0.0.1",
      port: String(SSH_PORT),
      username: OTP_USERNAME,
      password: PASSWORD,
    },
    "main form",
  );
  await until("the server's question", async () =>
    (await text(loginPrompt)).includes("Verification code:"),
  );
  if (!(await text(loginPrompt)).includes("authenticator app")) {
    fail("the question's instructions are not shown");
  }
  // A device's question carries the app's own line naming the host, its
  // words quoted below it, and never the app's mark (#345).
  if (
    (await text(`${loginPrompt} [data-login-asker]`)).trim() !==
    "127.0.0.1 asks; your answer is sent to it."
  ) {
    fail("the device's question does not say which host asks");
  }
  if (
    !(await text(`${loginPrompt} [data-device-words]`)).includes(
      "authenticator app",
    )
  )
    fail("the device's words are not quoted under the app's line");
  if (await exists(`${loginPrompt}[data-app-question]`))
    fail("the device's question is framed as the app's");
  if (
    (await text(`${loginPrompt} [data-login-send]`)).trim() !==
      "Send to 127.0.0.1" ||
    !(await exists(`${loginPrompt} [data-device-label]`))
  )
    fail("the device's question does not name the host at its fields");
  await screenshot("login-question");
  for (const control of ["[name=answer-0]", "button[type=submit]"])
    await reachable(evaluate, `${loginPrompt} ${control}`);
  await fillForm({ "answer-0": ONE_TIME_CODE }, loginPrompt);
  await connected();
  if (await exists(loginPrompt)) fail("the question stayed on screen");
  step("a one-time code the server asked for was shown and answered");
  await sessionAction(evaluate, "disconnect");

  // The device's login banner (#134) is in the terminal before the
  // question, which leaves it readable above. The ended bar's "New
  // connection" is drawn a moment after the disconnect: clicked until the
  // form is there.
  await until("the quick-connect form", async () => {
    if (await exists("input[name=host]")) return true;
    await click("New connection").catch(() => {});
    return false;
  });
  await fillForm(
    {
      host: "127.0.0.1",
      port: String(BANNER_PORT),
      username: OTP_USERNAME,
      password: PASSWORD,
    },
    "main form",
  );
  // A port of its own, so its host key is asked about first (the key
  // exchange comes before any banner): trusted for this connection.
  const trustOnce = "[data-host-key=first-use] [data-decision=trustOnce]";
  await until("the banner server's host-key question", () =>
    exists(`${trustOnce}:not(:disabled)`),
  );
  await mouseClick(evaluate, trustOnce);
  await until("the question after the banner", async () =>
    (await text(loginPrompt)).includes("Verification code:"),
  );
  await until("the login banner in the terminal", async () => {
    const shown = await screen();
    return (
      shown.includes("AUTHORIZED ACCESS ONLY") &&
      shown.includes("This is the test server's login banner.")
    );
  });
  await until("the card's note on the banner", () =>
    exists(`${loginPrompt} [data-login-banner-above]`),
  );
  await screenshot("login-banner");
  await fillForm({ "answer-0": ONE_TIME_CODE }, loginPrompt);
  await connected();
  if (!(await screen()).includes("AUTHORIZED ACCESS ONLY"))
    fail("the login banner left the terminal once connected");
  step("the device's login banner was shown before its question");
  await sessionAction(evaluate, "disconnect");

  // Profiles that log in with the SSH agent.
  const createAgentProfile = async (name, username) => {
    await newProfile(evaluate);
    await until("the profile form", () =>
      exists(`${profilesDialog} [name=profile-auth]`),
    );
    await evaluate(`(() => {
      const select = document.querySelector("${profilesDialog} [name=profile-auth]");
      select.value = "agent";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await until("the agent note", () =>
      exists(`${profilesDialog} [data-agent-note]`),
    );
    if (await exists(`${profilesDialog} [name=profile-password]`)) {
      fail("an agent profile asks for a password");
    }
    await fillForm(
      { "profile-name": name, "profile-username": username },
      `${profilesDialog} form`,
    );
    await until("the agent profile listed", async () =>
      (await text(`${profilesDialog} [data-profile="${name}"]`)).includes(
        `${username}, SSH agent`,
      ),
    );
    await showSideView(evaluate, "hosts");
    await showDetails(evaluate);
  };
  await createAgentProfile("agent-login", USERNAME);
  await createAgentProfile("agent-stranger", "stranger");
  step("profiles that use the SSH agent were created");

  await useProfile("agent-login");
  await doubleClick(hostRow);
  await connected();
  if (
    !(await text(`${SHOWN_SESSION} .session header`)).includes(
      `${USERNAME}@smoke-r1`,
    )
  ) {
    fail("the agent session is not titled with the profile's username");
  }
  step("a profile using the SSH agent logged in with the agent's key");
  await sessionAction(evaluate, "disconnect");

  // An encrypted key with no passphrase stored asks for it over the tab
  // (#121): hidden, with the tries said, asked again when wrong, and the
  // right one logs in.
  await newProfile(evaluate);
  await until("the profile form", () =>
    exists(`${profilesDialog} [name=profile-auth]`),
  );
  await evaluate(`(() => {
    const select = document.querySelector("${profilesDialog} [name=profile-auth]");
    select.value = "private_key";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await until("the key file field", () =>
    exists(`${profilesDialog} [name=profile-key-file]`),
  );
  await fillForm(
    {
      "profile-name": "key-asks",
      "profile-username": USERNAME,
      "profile-key-file": encryptedKey,
    },
    `${profilesDialog} form`,
  );
  await until("the key profile listed", () =>
    exists(`${profilesDialog} [data-profile="key-asks"]`),
  );
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);
  await useProfile("key-asks");
  await doubleClick(hostRow);
  const passphraseCard = `${loginPrompt}[data-passphrase-prompt]`;
  await until("the passphrase asked over the tab", () =>
    exists(passphraseCard),
  );
  if (
    !(await evaluate(
      `document.querySelector(${JSON.stringify(`${passphraseCard} input[name=answer-0]`)}).type === "password"`,
    ))
  ) {
    fail("the passphrase is not hidden as it is typed");
  }
  if (!(await text(passphraseCard)).includes("Try 1 of 3; Cancel stops.")) {
    fail(`the tries are not said: ${await text(passphraseCard)}`);
  }
  if (
    !(await exists(`${passphraseCard} [data-passphrase-remember]`)) ||
    !(await exists(`${passphraseCard} [data-passphrase-save]`))
  ) {
    fail("the passphrase question has no remember or save box");
  }
  await screenshot("key-passphrase");
  await fillForm({ "answer-0": "not the passphrase" }, passphraseCard);
  await until("the passphrase asked again", async () =>
    (await text(passphraseCard)).includes("Wrong passphrase."),
  );
  if (!(await text(passphraseCard)).includes("Try 2 of 3; Cancel stops.")) {
    fail(`the second try is not said: ${await text(passphraseCard)}`);
  }
  // The boxes are ticked on the right try: "Save in the profile" keeps it.
  await evaluate(
    `document.querySelector(${JSON.stringify(`${passphraseCard} [data-passphrase-save]`)}).click()`,
  );
  await fillForm({ "answer-0": KEY_PASSPHRASE }, passphraseCard);
  await connected();
  // A save that failed is told in the terminal: say why, not only that
  // the profile lacks it.
  const afterSave = await screen();
  if (afterSave.includes("could not be saved in the profile")) {
    fail(`the passphrase could not be saved in the profile: ${afterSave}`);
  }
  step(
    "an encrypted key with no stored passphrase asked for it, twice, and logged in",
  );
  await sessionAction(evaluate, "disconnect");
  // Saved in the profile, the next connection asks nothing.
  await doubleClick(hostRow);
  await connected();
  if (await exists(passphraseCard)) {
    fail("the saved passphrase was asked for again");
  }
  step("a passphrase saved in the profile is not asked for again");
  await sessionAction(evaluate, "disconnect");
  // The profile holds it, not only this run's memory: its form says a
  // passphrase is stored.
  await openProfiles(evaluate);
  await mouseClick(
    evaluate,
    `${profilesDialog} [data-profile="key-asks"] [data-profile-edit]`,
  );
  const storedPassphrase = `${profilesDialog} [name=profile-passphrase]`;
  await until("the key profile's form", () => exists(storedPassphrase));
  if (
    (await evaluate(
      `document.querySelector(${JSON.stringify(storedPassphrase)}).placeholder`,
    )) !== "Unchanged"
  ) {
    fail(
      "the passphrase was not saved in the key-asks profile, or the Credentials view did not show it",
    );
  }
  await evaluate(`[...document.querySelectorAll("${profilesDialog} form.profile button")]
    .find((button) => button.textContent.trim() === "Cancel").click()`);
  await until("the credentials lists", () =>
    exists(`${profilesDialog}[data-mode=list]`),
  );
  step("the passphrase was saved in the profile the session used");

  // The profile names its key, picked from the agent's list (#122): the
  // key is shown with its fingerprint, "only this key" is kept, and the
  // login still works with it.
  const agentProfileRow = `${profilesDialog} [data-profile="agent-login"]`;
  const editAgentKey = async (key, only) => {
    await openProfiles(evaluate);
    await mouseClick(evaluate, `${agentProfileRow} [data-profile-edit]`);
    await until("the agent key list", () =>
      evaluate(
        `document.querySelectorAll("${profilesDialog} [data-agent-key] option").length > 1`,
      ),
    );
    await evaluate(`(() => {
      const form = document.querySelector("${profilesDialog} form.profile");
      const select = form.querySelector("[data-agent-key]");
      select.value = ${JSON.stringify(key)} || select.options[0].value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      const only = form.querySelector("[name=profile-agent-only]");
      only.checked = ${only};
      only.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await evaluate(
      `document.querySelector("${profilesDialog} form.profile").requestSubmit()`,
    );
  };
  await openProfiles(evaluate);
  await mouseClick(evaluate, `${agentProfileRow} [data-profile-edit]`);
  await until("the agent key list", () =>
    evaluate(
      `document.querySelectorAll("${profilesDialog} [data-agent-key] option").length > 1`,
    ),
  );
  const keyOption = await evaluate(
    `document.querySelectorAll("${profilesDialog} [data-agent-key] option")[1].value`,
  );
  if (!keyOption.startsWith("SHA256:"))
    fail(`the agent's key is not listed by fingerprint (${keyOption})`);
  await screenshot("agent-key-form");
  await mouseClick(
    evaluate,
    `${profilesDialog} form.profile button[type=button]`,
  );
  await editAgentKey(keyOption, true);
  await until(
    "the named key listed",
    async () =>
      (await text(`${agentProfileRow} small`)) ===
      `${USERNAME}, SSH agent, only key ${keyOption}`,
  );
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);
  await doubleClick(hostRow);
  await connected();
  step("a profile naming the agent's key, alone, logged in with it");
  await sessionAction(evaluate, "disconnect");
  await editAgentKey("", false);
  await until(
    "the key cleared",
    async () =>
      (await text(`${agentProfileRow} small`)) === `${USERNAME}, SSH agent`,
  );
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);

  // The server takes none of the agent's keys for this user: the user is
  // told why and logs in with a password instead.
  await useProfile("agent-stranger");
  await doubleClick(hostRow);
  await until("the agent failure", async () =>
    (await status()).includes("accepted none of the SSH agent's keys"),
  );
  await until("the failure explained over the terminal", async () =>
    (await text("[data-password-fallback]")).includes(
      "accepted none of the SSH agent's keys",
    ),
  );
  // With what to check (#116).
  if (
    !(await text("[data-password-fallback] [data-session-advice]")).includes(
      "that the device has your public key",
    )
  ) {
    fail("the agent failure does not say what to check");
  }
  await screenshot("agent-refused");
  await click("Log in with a password");
  await until("the password prompt", () => exists("main input[name=password]"));
  if (!(await text("main [role=alert]")).includes("SSH agent")) {
    fail("the password prompt does not say why it is asked");
  }
  const prefilled = await evaluate(
    `document.querySelector("main input[name=username]").value`,
  );
  if (prefilled !== "stranger") {
    fail(`the profile's username is not filled in (${prefilled})`);
  }
  await fillForm({ username: USERNAME, password: PASSWORD }, "main form");
  await connected();
  step("an agent without an accepted key fell back to a password prompt");
  await sessionAction(evaluate, "disconnect");

  // A password the team's secret manager keeps (#177): the profile holds
  // where it is, and the manager's client (a stand-in, named in the
  // Preferences) is run when the login needs it.
  const standIn = secretManagerStandIn();
  await openPreferences(evaluate);
  const managerRow =
    "[data-secret-managers] [data-secret-manager=one_password]";
  await until("no client found before one is named", () =>
    exists(`${managerRow} [data-secret-manager-state=missing]`),
  );
  await evaluate(`(() => {
    const field = document.querySelector("${managerRow} input");
    field.value = ${JSON.stringify(standIn.program)};
    field.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await until("the client named, with its full path", async () =>
    (await text(`${managerRow} [data-secret-manager-state=found]`)).includes(
      standIn.program,
    ),
  );
  await screenshot("secret-managers");
  await closePreferences(evaluate);
  await newProfile(evaluate);
  await evaluate(`(() => {
    const select = document.querySelector("${profilesDialog} [name=profile-secret-manager]");
    select.value = "one_password";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await until(
    "the reference asked for instead of the password",
    async () =>
      (await exists(`${profilesDialog} [name=profile-secret-reference]`)) &&
      !(await exists(`${profilesDialog} [name=profile-password]`)) &&
      (await exists(`${profilesDialog} [data-secret-client=found]`)),
  );
  await screenshot("profile-in-a-secret-manager");
  await fillForm(
    {
      "profile-name": "team-manager",
      "profile-username": USERNAME,
      "profile-secret-reference": "op://lab/core/password",
    },
    `${profilesDialog} form`,
  );
  await until("the profile listed with its manager", async () =>
    (await text(`${profilesDialog} [data-profile="team-manager"]`)).includes(
      `${USERNAME}, password in 1Password`,
    ),
  );
  if (standIn.calls().length !== 0)
    fail("the manager's client ran before any login");
  await showSideView(evaluate, "hosts");
  await showDetails(evaluate);
  await useProfile("team-manager");

  // While the manager waits for the user, the window says who is asked,
  // and Stop ends it: the session says why, and nothing was sent.
  standIn.lock();
  await doubleClick(hostRow);
  const lookupCard = "[data-secret-lookups] [data-secret-lookup=team-manager]";
  await until("the card that says who is asked", async () =>
    (await text(lookupCard))
      .replace(/\s+/g, " ")
      .includes("is asked for the password of the profile team-manager"),
  );
  await until("the terminal says who is asked", async () =>
    (await screen()).includes("asking 1Password for the password"),
  );
  await screenshot("secret-manager-asked");
  // The window says so before the client runs. Stopped sooner, the client
  // ends without having written down its call.
  await until("the client run", () => standIn.calls().length === 1);
  await mouseClick(evaluate, `${lookupCard} [data-secret-lookup-stop]`);
  await until("the session closed, saying why", async () =>
    (await status()).includes("1Password did not give the password"),
  );
  await until(
    "the card gone",
    async () => !(await exists("[data-secret-lookups]")),
  );
  standIn.unlock();
  await doubleClick(hostRow);
  await connected();
  if (await exists("input[name=password]")) fail("a password was asked for");
  const calls = standIn.calls();
  // Node makes a path of its first argument.
  const asRun = ([first, ...rest]) => [basename(first), ...rest].join(" ");
  const expected = "read --no-newline op://lab/core/password";
  if (calls.length !== 2 || calls.some((args) => asRun(args) !== expected))
    fail(`the manager's client was run with ${JSON.stringify(calls)}`);
  step("a password kept in a secret manager was asked for, stopped, and used");
  await sessionAction(evaluate, "disconnect");

  await changeField("[name=setting-credential_profile]", "");
  await until(
    "the profile cleared from the host file",
    () => !readFileSync(hostFile, "utf8").includes("credential_profile"),
  );
}

/** A host on an old device (the test server restricted to legacy
 * algorithms) fails to negotiate with the switch off, and the failure
 * lists what the device offered and suggests the switch; with the switch
 * turned on in the side panel it connects, marked as using legacy crypto. */
export async function legacyCrypto({
  evaluate,
  text,
  click,
  fillForm,
  changeField,
  doubleClick,
  hostKeyCheck,
  decideHostKey,
  status,
  screen,
  screenshot,
  step,
}) {
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${JSON.stringify(selector)})`);
  const hostRow = 'nav [data-host="Lab/old-switch.yaml"]';
  const hostFile = join(workspace, "Lab", "old-switch.yaml");
  const failureCard = "[data-negotiation-failure]";
  const marker = "[data-legacy-crypto]";
  const hasButton = (label) =>
    evaluate(
      `[...document.querySelectorAll("button")].some((b) => b.textContent.trim() === ${JSON.stringify(label)} && b.checkVisibility())`,
    );
  // Ends the session and goes back to the quick-connect view.
  const newConnection = async () => {
    await until("the New connection button", () => hasButton("New connection"));
    await click("New connection");
  };
  const logIn = async () => {
    await doubleClick(hostRow);
    await until(
      "the login prompt for the old device",
      async () =>
        (await text("main")).includes(`127.0.0.1:${OLD_DEVICE_PORT}`) &&
        (await exists("main input[name=password]")),
    );
    // A host with no credential profile says where one keeps the login
    // (#116).
    if (
      !(await text("main [data-credentials-hint]")).includes(
        "Credential profile setting",
      )
    ) {
      fail("the login asked for does not say how to keep it");
    }
    await fillForm({ username: USERNAME, password: PASSWORD }, "main form");
  };

  await sessionAction(evaluate, "disconnect", SHOWN_SESSION, 0).catch(() => {});
  await click("New connection").catch(() => {});
  writeFileSync(
    hostFile,
    `name: old-switch\naddress: 127.0.0.1\nport: ${OLD_DEVICE_PORT}\n`,
  );
  await until("the old device in the tree", () => exists(hostRow));

  // Switch off: only modern algorithms are offered, and the device has none.
  await logIn();
  const failure = await until("the failed negotiation", async () =>
    (await exists(`${failureCard}[data-negotiation-failure=legacy-would-help]`))
      ? text(failureCard)
      : null,
  );
  for (const expected of [
    "No key-exchange algorithm in common with the device",
    "Turning on Legacy crypto would help",
    "diffie-hellman-group14-sha1",
    "ssh-rsa",
    "aes128-cbc",
    "hmac-sha1",
  ]) {
    if (!failure.includes(expected)) {
      fail(`the negotiation failure does not show "${expected}": ${failure}`);
    }
  }
  if (await exists(marker)) fail("a failed session is marked as legacy");
  await reachable(evaluate, `${failureCard} button`);
  await screenshot("negotiation-failure");
  step("a failed negotiation listed the device's algorithms and the switch");

  // Switch on, in the side panel: the session connects, marked.
  await newConnection();
  await mouseClick(evaluate, hostRow);
  await showDetails(evaluate);
  await until("the old device's side panel", async () =>
    (await text(".side h2")).includes("old-switch"),
  );
  await changeField("[name=setting-legacy_crypto]", "on");
  await until("the switch in the host file", () =>
    readFileSync(hostFile, "utf8").includes("legacy_crypto: true\n"),
  );
  await logIn();
  await hostKeyCheck("first-use");
  await decideHostKey("trustOnce");
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  await until("the shell prompt", async () =>
    (await screen()).includes("test-ssh$"),
  );
  const legacy = await until("the legacy-crypto marker", () =>
    evaluate(
      `document.querySelector(${JSON.stringify(marker)})?.getAttribute("data-legacy-crypto")`,
    ),
  );
  if (!legacy.includes("diffie-hellman-group14-sha1")) {
    fail(`the marker does not name the legacy algorithms: ${legacy}`);
  }
  if ((await text(marker)).trim() !== "Legacy crypto") {
    fail(`the marker reads "${await text(marker)}"`);
  }
  await checkHeaderLine(evaluate, SHOWN_SESSION, ["[data-legacy-crypto]"]);
  await screenshot("legacy-crypto");
  step("with the switch on, the old device connected, marked legacy crypto");
  await sessionAction(evaluate, "disconnect");

  // A modern device is not marked.
  await newConnection();
  await until("the quick-connect form", () => exists("input[name=host]"));
  await fillForm(
    {
      host: "127.0.0.1",
      port: String(SSH_PORT),
      username: USERNAME,
      password: PASSWORD,
    },
    "main form",
  );
  await until(
    "the Connected status",
    async () => (await status()) === "Connected",
  );
  if (await exists(marker)) fail("a modern session is marked as legacy");
  if (await exists("[data-unencrypted]")) {
    fail("an SSH session is marked unencrypted");
  }
  step("a modern session is not marked");
  await sessionAction(evaluate, "disconnect");
  await newConnection();

  rmSync(hostFile);
  await until(
    "the old device gone from the tree",
    async () => !(await exists(hostRow)),
  );
}

/**
 * An administrator's policy (#176): while its file says so, outdated
 * algorithms and the update check are locked in the window, a host that
 * turns Legacy crypto on fails to negotiate and is offered no way round, and
 * a mistake in the file stays on screen. While it requires session logs, a
 * session whose log cannot be written does not start; while it requires the
 * vault, which is off, a card asks for it; while it forbids forwards and the
 * temporary servers, script jobs and workspaces from other folders, their
 * screens say so. The file is gone again, and nothing locked, before the next
 * step.
 */
export async function organisationPolicy({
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
  const disabled = (selector) =>
    evaluate(
      `document.querySelector(${JSON.stringify(selector)})?.disabled ?? null`,
    );
  const hostRow = 'nav [data-host="Lab/policy-switch.yaml"]';
  const hostFile = join(workspace, "Lab", "policy-switch.yaml");
  const hostText = `name: policy-switch\naddress: 127.0.0.1\nport: ${OLD_DEVICE_PORT}\nlegacy_crypto: true\nlogging: false\n`;
  const legacy = `${HOST_EDITOR} [name=setting-legacy_crypto]`;
  const legacyHeld = `${HOST_EDITOR} [data-setting=legacy_crypto] [data-held=legacy_crypto]`;
  const logging = `${HOST_EDITOR} [name=setting-logging]`;
  const loggingHeld = `${HOST_EDITOR} [data-setting=logging] [data-held=session_logs]`;
  const checkBox = "[name=preference-check-for-updates]";
  const logFolderField = "[name=preference-log-folder]";
  const notice = "[data-policy-notice]";
  // A file where the policy's log folder would be, so that no log can be
  // written there.
  const logFolder = join(userData, "policy-logs");
  const report = async () => (await invokeShell(evaluate, "policy_get")).report;

  if ((await report()).set) {
    fail("this computer has a policy of its own: the smoke test needs none");
  }
  writeFileSync(hostFile, hostText);
  await until("the policy's host in the tree", () => exists(hostRow));
  // The host's settings, in its editor tab: the side panel only sums it up.
  const showHost = async () => {
    await mouseClick(evaluate, hostRow);
    await showDetails(evaluate);
    await until("the policy's host in the side panel", async () =>
      (await text(".side h2")).includes("policy-switch"),
    );
    await openHostEditor(evaluate);
  };
  await showHost();
  await until(
    "Legacy crypto free to change without a policy",
    async () => (await disabled(legacy)) === false,
  );

  try {
    mkdirSync(dirname(policyFile), { recursive: true });
    writeFileSync(
      policyFile,
      "legacy_crypto: forbidden\nupdate_check: forbidden\n",
    );

    // The host's own setting is locked, and says who turns it on.
    await until(
      "Legacy crypto locked in the host's settings",
      async () =>
        (await disabled(legacy)) === true &&
        (await exists(`${legacyHeld}[data-held-overrides]`)),
    );
    const note = await text(legacyHeld);
    if (!note.includes("your organisation does not allow it")) {
      fail(`the locked setting says: ${note}`);
    }
    if (await exists(notice)) {
      fail(`a policy that is in order shows a notice: ${await text(notice)}`);
    }
    await screenshot("policy-host-setting");
    await closeHostEditor(evaluate);
    step("a policy locked Legacy crypto in the settings of a host");

    // The session is offered modern algorithms only, and no way round.
    await doubleClick(hostRow);
    await until("the login prompt under the policy", async () =>
      (await exists("main input[name=password]"))
        ? (await text("main")).includes(`127.0.0.1:${OLD_DEVICE_PORT}`)
        : false,
    );
    await fillForm({ username: USERNAME, password: PASSWORD }, "main form");
    const card = `${SHOWN_SESSION} [data-negotiation-failure]`;
    await until("the failed negotiation under the policy", () => exists(card));
    const failure = await text(card);
    if (
      !(await exists(`${card}[data-negotiation-failure=not-allowed]`)) ||
      !failure.includes("your organisation does not allow") ||
      failure.includes("Turning on Legacy crypto would help") ||
      (await exists(`${card} [data-system-ssh]`))
    ) {
      fail(`the failure under the policy: ${failure}`);
    }
    await screenshot("policy-negotiation-failure");
    await click("New connection");
    if (readFileSync(hostFile, "utf8") !== hostText) {
      fail("the policy changed the host's file");
    }
    step("under the policy, an old device was refused with no way round");

    // Preferences say what is decided, and lock it.
    await openPreferences(evaluate);
    await until("the policy in the preferences", () =>
      exists(`${PREFERENCES} [data-policy=applied]`),
    );
    for (const setting of ["legacy_crypto", "update_check"]) {
      if (
        !(await exists(
          `${PREFERENCES} [data-policy-setting=${setting}][data-policy-rule=forbidden]`,
        ))
      ) {
        fail(`the preferences do not list ${setting} as forbidden`);
      }
    }
    if (
      (await disabled(checkBox)) !== true ||
      (await disabled("[data-update-check-now]")) !== true ||
      !(await exists(`${PREFERENCES} [data-held=update_check]`))
    ) {
      fail("the update check is not locked in the preferences");
    }
    await screenshot("policy-preferences");
    await closePreferences(evaluate);
    await showHost();
    step("the preferences listed the policy and locked the update check");

    // Session logs required: locked too, and no session without one.
    writeFileSync(logFolder, "");
    writeFileSync(
      policyFile,
      `session_logs: required\nlog_folder: '${logFolder}'\n`,
    );
    await until(
      "Logging locked in the host's settings",
      async () =>
        (await disabled(logging)) === true &&
        (await exists(`${loggingHeld}[data-held-overrides]`)),
    );
    const required = await text(loggingHeld);
    if (!required.includes("your organisation requires it")) {
      fail(`the locked Logging says: ${required}`);
    }
    await screenshot("policy-logging-setting");
    await closeHostEditor(evaluate);
    await doubleClick(hostRow);
    await until("the login prompt while logs are required", async () =>
      (await exists("main input[name=password]"))
        ? (await text("main")).includes(`127.0.0.1:${OLD_DEVICE_PORT}`)
        : false,
    );
    await fillForm({ username: USERNAME, password: PASSWORD }, "main form");
    const ended = `${SHOWN_SESSION} [data-session-ended]`;
    await until("the session refused for its log", () => exists(ended));
    const refused = await text(ended);
    if (
      !refused.includes("your organisation requires a log of every session") ||
      !(await exists(`${ended} [data-session-advice]`))
    ) {
      fail(`the session without a log says: ${refused}`);
    }
    await screenshot("policy-session-not-logged");
    await click("New connection");
    step(
      "with session logs required, a session that cannot have one is refused",
    );

    // Preferences say where the logs go, and lock that.
    await openPreferences(evaluate);
    await until("the policy's log folder in the preferences", async () =>
      (await exists(`${PREFERENCES} [data-policy-setting=log_folder]`))
        ? (
            await text(
              `${PREFERENCES} [data-policy-setting=log_folder] [data-policy-value]`,
            )
          ).includes(logFolder)
        : false,
    );
    if (
      !(await exists(
        `${PREFERENCES} [data-policy-setting=session_logs][data-policy-rule=required]`,
      )) ||
      (await disabled(logFolderField)) !== true ||
      (await disabled("[data-log-folder-browse]")) !== true ||
      !(await exists(`${PREFERENCES} [data-held=log_folder]`))
    ) {
      fail("the log folder is not locked in the preferences");
    }
    await screenshot("policy-log-folder");
    await closePreferences(evaluate);
    step("the preferences listed the policy's log folder and locked it");

    // The vault required while it is off: a card leads to where it is turned
    // on, and what the policy says of its locks is shown there.
    writeFileSync(
      policyFile,
      "vault: required\nvault_lock_minutes: 15\nvault_lock_with_computer: required\n",
    );
    const vaultCard = "[data-vault-notice=required]";
    await until("the card for the vault the policy requires", () =>
      exists(vaultCard),
    );
    const asked = await text(vaultCard);
    if (!asked.includes("Your organisation requires the vault")) {
      fail(`the card for the required vault says: ${asked}`);
    }
    await screenshot("policy-vault-card");
    await mouseClick(evaluate, `${vaultCard} button[data-vault-notice=open]`);
    await until("the required vault in the preferences", () =>
      exists(`${PREFERENCES} [data-vault-status=off] [data-held=vault]`),
    );
    // Its locks are shown among its settings once it is on; until then the
    // policy's part lists them.
    const minutes = `${PREFERENCES} [data-policy-setting=vault_lock_minutes] [data-policy-value]`;
    if (
      !(await exists(
        `${PREFERENCES} [data-policy-setting=vault][data-policy-rule=required]`,
      )) ||
      !(await exists(
        `${PREFERENCES} [data-policy-setting=vault_lock_with_computer][data-policy-rule=required]`,
      )) ||
      !(await exists(minutes)) ||
      !(await text(minutes)).includes("15")
    ) {
      fail("the preferences do not list the policy's rules for the vault");
    }
    await screenshot("policy-vault-preferences");
    await closePreferences(evaluate);
    await showHost();
    step("a policy that requires the vault asks for it, and leads to it");

    // The ways around the network's own rules: a host's agent forwarding and
    // port forwards, the temporary servers and shared jump host logins.
    writeFileSync(
      policyFile,
      "agent_forwarding: forbidden\nport_forwards: forbidden\ntemporary_servers: forbidden\nshared_jump_logins: forbidden\n",
    );
    const agent = `${HOST_EDITOR} [name=setting-agent_forwarding]`;
    const forwards = `${HOST_EDITOR} [data-forwards-setting] [data-held=port_forwards]`;
    await until(
      "Agent forwarding locked in the host's settings",
      async () => (await disabled(agent)) === true && (await exists(forwards)),
    );
    const noForwards = await text(forwards);
    if (!noForwards.includes("does not allow port forwards")) {
      fail(`the port forwards under the policy say: ${noForwards}`);
    }
    await screenshot("policy-forwards");
    await openPreferences(evaluate);
    await until(
      "shared jump host logins locked in the preferences",
      async () =>
        (await disabled("[name=preference-shared-jumps]")) === true &&
        (await exists(`${PREFERENCES} [data-held=shared_jump_logins]`)),
    );
    await closePreferences(evaluate);
    await pressKey(evaluate, "k", "KeyK", CTRL);
    await until("the palette", () => exists("input[name=palette-query]"));
    await paletteChoose(
      evaluate,
      "tftp",
      '[data-palette-command="tftp-server"]',
    );
    await until("the TFTP panel under the policy", () =>
      exists("[data-dialog=tftp] [data-held=temporary_servers]"),
    );
    if ((await disabled("[data-tftp-start]")) !== true) {
      fail("the TFTP server can be started under the policy");
    }
    await screenshot("policy-tftp-server");
    await mouseClick(evaluate, "[data-tftp-close]");
    await until(
      "the TFTP panel closed",
      async () => !(await exists("[data-dialog=tftp]")),
    );
    await showHost();
    step("a policy closed forwards, temporary servers and shared jump logins");

    // What a workspace may start, and where one is opened from.
    const allowed = join(userData, "policy-workspaces");
    writeFileSync(
      policyFile,
      `script_jobs: forbidden\nproxy_commands: forbidden\nworkspace_folders:\n  - '${allowed}'\n`,
    );
    const commands = `${HOST_EDITOR} [data-setting=proxy_command] [data-held=proxy_commands]`;
    await until("the note on proxy commands in the host's settings", () =>
      exists(commands),
    );
    if (!(await text(commands)).includes("does not allow proxy commands")) {
      fail(`the proxy command under the policy says: ${await text(commands)}`);
    }
    await closeHostEditor(evaluate);
    await openScriptJob(evaluate, "Lab");
    await until("the script job under the policy", () =>
      exists(`${JOB_TAB} [data-held=script_jobs]`),
    );
    await screenshot("policy-script-job");
    await mouseClick(evaluate, `${JOB_TAB} [data-job=dismiss]`);
    await until(
      "the script job's tab closed",
      async () => !(await exists(JOB_TAB)),
    );
    // The hosts in it are needed again.
    await expandFolder(
      evaluate,
      'nav button[data-item=folder][data-path="Lab"]',
    );
    await chooseEntry(evaluate, "[data-workspace-menu]", "workspaces");
    const folders = "[data-dialog=workspaces] [data-held=workspace_folders]";
    await until("the allowed folders in the switcher", () => exists(folders));
    if (!(await text(folders)).includes(allowed)) {
      fail(`the switcher under the policy says: ${await text(folders)}`);
    }
    await screenshot("policy-workspace-folders");
    await pressKey(evaluate, "Escape", "Escape");
    await until(
      "the switcher closed",
      async () => !(await exists("[data-dialog=workspaces]")),
    );
    const elsewhere = join(userData, "policy-elsewhere");
    // Refused is what is wanted here, so not through `invokeShell`.
    const creation = await evaluate.devtools.send("Runtime.evaluate", {
      expression: `window.__TAURI_INTERNALS__.invoke("workspace_create", ${JSON.stringify({ path: elsewhere })}).then(() => "it was made", String)`,
      awaitPromise: true,
      returnByValue: true,
    });
    const notOpened = creation.result.value ?? "";
    if (
      !notOpened.includes("allows workspaces in these folders only") ||
      existsSync(elsewhere)
    ) {
      fail(`a workspace elsewhere under the policy: ${notOpened}`);
    }
    // The open one is read again as before.
    const lateRow = 'nav [data-host="Lab/policy-late.yaml"]';
    const lateFile = join(workspace, "Lab", "policy-late.yaml");
    writeFileSync(lateFile, "address: 127.0.0.1\n");
    await until("a new host in the open workspace", () => exists(lateRow));
    rmSync(lateFile);
    await until(
      "the new host gone again",
      async () => !(await exists(lateRow)),
    );
    await showHost();
    step("a policy closed script jobs, proxy commands and other folders");

    // A mistake: a notice that stays, and the other rules go on.
    writeFileSync(
      policyFile,
      "legacy_crypto: forbidden\nupdate_check: sometimes\n",
    );
    const said = await until("the notice of the policy's mistake", async () =>
      (await exists(notice)) ? text(`${notice} [data-policy-notice-text]`) : "",
    );
    if (!said.includes("has a mistake") || !said.includes("update_check")) {
      fail(`the notice of the policy's mistake: ${said}`);
    }
    if ((await disabled(legacy)) !== true) {
      fail("a mistake in one line of the policy let go of another");
    }
    await screenshot("policy-notice");
    await mouseClick(evaluate, "[data-policy-notice-fold]");
    await until("the notice folded, not gone", () =>
      evaluate(`(() => {
        const fold = document.querySelector("[data-policy-notice-fold]");
        const said = document.querySelector("[data-policy-notice-text]");
        return fold?.getAttribute("aria-expanded") === "false" && !said.checkVisibility();
      })()`),
    );
    step("a mistake in the policy stayed on screen, and folds away");
  } finally {
    // With its folder: a copy that starts later finds neither.
    rmSync(dirname(policyFile), { recursive: true, force: true });
    rmSync(logFolder, { force: true });
  }

  await until(
    "no policy any more",
    async () =>
      !(await report()).set &&
      !(await exists(notice)) &&
      (await disabled(legacy)) === false &&
      (await disabled(logging)) === false,
  );
  await closeHostEditor(evaluate);
  // The editor's tab left its neighbour shown: one that has ended goes back to
  // the connect view, where the next part starts in the whole row.
  if ((await status()) !== "Connected") {
    if (!(await exists(".slot.connect"))) await click("New connection");
    await until("the connect view after the policy", () =>
      exists(".slot.connect"),
    );
  }
  rmSync(hostFile);
  await until(
    "the policy's host gone from the tree",
    async () => !(await exists(hostRow)),
  );
  step("without its file, the policy let go of everything");
}
