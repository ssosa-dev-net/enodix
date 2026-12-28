// The main window on a switch to another workspace (#518). Both have a host
// `core-sw1.yaml` and a profile `admin`, for other devices: what was open
// for the first one closes with it, a notice says what and why, and what is
// sent meanwhile names the workspace it was made for.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import App from "./App.svelte";
import { leftBehind } from "./lib/leftBehind.svelte";
import { inventory, setWorkspace } from "./lib/inventory.svelte";
import { addDraft } from "./lib/jobTabs.svelte";
import type { Layout } from "./lib/layout";
import { lostComments } from "./lib/lostComments.svelte";
import { preferences, type SideView } from "./lib/preferences.svelte";
import { deleteSnippet } from "./lib/workspace";
import {
  opened,
  fakeShell,
  pending,
  sessionEvents,
  settle,
  type FakeShell,
  type SessionChannels,
} from "./test/shell";
import { rootAt, workspaceView } from "./test/workspace";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

const A = "/ws/site-a";
const B = "/ws/site-b";
const HOST = "core-sw1.yaml";

const view = (root: string) =>
  workspaceView(root, [
    {
      id: HOST,
      name: "core-sw1",
      address: root === A ? "10.1.1.1" : "10.2.2.2",
    },
  ]);

/** The profiles of a workspace: `admin` in both. */
const PROFILES = {
  profiles: [
    {
      name: "admin",
      username: "netops",
      auth: { kind: "password" },
      has_enable_secret: false,
    },
  ],
  missing: [],
  secrets: [],
  proxy_logins: [],
  needs_vault: false,
  no_keychain: null,
};

/** One pane showing the sessions of `tabs`; none: the connect view. */
function layout(revision: number, tabs: number[]): Layout {
  return {
    root: { kind: "pane", id: 1, tabs, active: tabs[0] ?? null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: Object.fromEntries(
      tabs.map((tab) => [String(tab), { kind: "session" }]),
    ),
    labels: {},
    revision,
  } as unknown as Layout;
}

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;
/** The preferences the core has at first. */
const DEFAULTS = { ...preferences.current };

beforeEach(() => {
  shell = fakeShell();
  // What the window reads as it starts: nothing to show.
  for (const list of [
    "config_backed_up",
    "data_notices",
    "jobs_live",
    "layout_names",
    "reserved_keys",
    "script_session_grants",
    "script_session_questions",
    "session_windows_list",
    "credential_agent_decisions",
    "credential_agent_requests",
  ])
    shell.answer(list, () => []);
  shell.answer("profiles_list", () => PROFILES);
  shell.answer("layout_reset", () => layout(1, []));
  shell.answer("layout_edit", () => ({ layout: layout(9, []), created: null }));
  shell.answer("workspace_restore", () => view(A));
  shell.answer("workspaces_list", () => [
    { path: A, name: "site-a", open: true, available: true },
    { path: B, name: "site-b", open: false, available: true },
  ]);
  shell.answer("session_windows_live", () => 0);
  shell.answer("session_windows_files", () => ({ transfers: 0, edits: 0 }));
  shell.answer("workspace_folder_kind", () => "workspace");
  shell.answer("workspace_open", () => view(B));
});

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  leftBehind.current = null;
  lostComments.current?.answer(false);
  preferences.current = DEFAULTS;
  setWorkspace(null);
});

async function start(side: SideView = "hosts") {
  shell.answer("preferences_get", () => ({ ...DEFAULTS, sideView: side }));
  shown = mount(App, { target: document.body });
  await settled();
}

async function settled() {
  await settle();
  flushSync();
  await settle();
  flushSync();
}

const find = <T extends HTMLElement>(selector: string) =>
  document.body.querySelector<T>(selector);

async function click(selector: string) {
  const button = find(selector);
  expect(button, selector).not.toBeNull();
  button!.click();
  await settled();
}

/** Opens the other workspace, as the user does from the workspaces. */
async function switchToB() {
  await chooseB();
  // Asked about first: the session goes on.
  if (find("[data-confirm-switch]")) await click("[data-switch=keep]");
  expect(shell.called("workspace_open").at(-1)?.args.path).toBe(B);
}

/** Picks the other workspace, and answers nothing it asks. */
async function chooseB() {
  window.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "O",
      code: "KeyO",
      ctrlKey: true,
      shiftKey: true,
      bubbles: true,
    }),
  );
  await settled();
  await click(`[data-workspace="${B}"]`);
  await settled();
}

const notice = () =>
  find("[data-left-behind]")?.textContent?.replace(/\s+/g, " ").trim();

/** Starts with the layout kept for the first workspace restored: a closed
 * tab of its host. */
async function startRestored() {
  shell.answer("layout_offer", () => ({
    tabs: 1,
    panes: 1,
    names: ["core-sw1"],
  }));
  shell.answer("layout_restore", () => ({
    layout: layout(2, [1]),
    tabs: [
      {
        tab: 1,
        saved: { kind: "host", host: HOST, protocol: "own", name: "core-sw1" },
        production: false,
      },
    ],
    released: [],
    windows: [],
    together: 1,
    dropped: 0,
  }));
  await start();
  await click("[data-layout-restore]");
}

test("the closed tabs of a restored layout close with their workspace", async () => {
  await startRestored();
  expect(shell.called("layout_restore")[0].args.workspace).toBe(A);
  expect(find("[data-connect-all]")).not.toBeNull();

  await switchToB();

  expect(shell.called("layout_edit").map((call) => call.args.edit)).toEqual([
    { kind: "closeTab", tab: 1 },
  ]);
  expect(find("[data-connect-all]")).toBeNull();
  expect(find("[data-closed-tab]")).toBeNull();
  expect(notice()).toBe(
    "Closed with the workspace site-a: the closed tab core-sw1. It belonged to " +
      "site-a, whose hosts and logins are not those of site-b. Open site-a again " +
      "to go on there.",
  );
  await click("[data-left-behind-dismiss]");
  expect(notice()).toBeUndefined();
});

test("Connect all names the workspace whose tabs it connects", async () => {
  shell.answer("layout_connect_restored", () => {
    throw "this belongs to the workspace site-a, but site-b is open now";
  });
  await startRestored();
  // Another one is open, and the tabs are still there.
  setWorkspace(view(B));
  await settled();
  await click("[data-connect-all]");

  expect(shell.called("layout_connect_restored")[0].args.workspace).toBe(A);
  expect(shell.called("session_open")).toEqual([]);
  expect(document.body.textContent).toContain(
    "The tabs could not be connected: this belongs to the workspace site-a",
  );
});

/** Opens the login form of the host, as a double click on it does. */
async function askForLogin(login: object = { kind: "prompt" }) {
  shell.answer("host_login", () => login);
  find(`[data-item="host"][data-path="${HOST}"]`)!.dispatchEvent(
    new MouseEvent("dblclick", { bubbles: true }),
  );
  await settled();
  expect(document.body.textContent).toContain("SSH to 10.1.1.1:22");
}

test("the login form of a host closes with its workspace", async () => {
  await start();
  await askForLogin();

  await switchToB();

  expect(document.body.textContent).not.toContain("SSH to 10.1.1.1");
  expect(find("[data-quick-mode=ssh]")).not.toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: the login form of core-sw1.",
  );
  expect(shell.called("session_open")).toEqual([]);
});

test("the login form says why the host's saved login is not used", async () => {
  await start();
  const why = "your organisation requires the vault, and it is off";
  await askForLogin({ kind: "withheld", profile: "lab", why });

  expect(find("[data-login-withheld]")!.textContent).toContain(
    `The credential profile lab is not used: ${why}.`,
  );
  // Not taken for one that could be kept in a profile.
  expect(find("[data-credentials-hint]")).toBeNull();
  expect(document.body.textContent).not.toContain("Cannot read");
});

test("a host asked about before the switch gets no login form after it", async () => {
  await start();
  let answer!: (login: unknown) => void;
  shell.answer("host_login", () => new Promise((give) => (answer = give)));
  find(`[data-item="host"][data-path="${HOST}"]`)!.dispatchEvent(
    new MouseEvent("dblclick", { bubbles: true }),
  );
  await settled();
  expect(shell.called("host_login")[0].args.workspace).toBe(A);
  await switchToB();

  answer({ kind: "prompt" });
  await settled();

  expect(document.body.textContent).not.toContain("SSH to ");
  expect(document.body.textContent).toContain(
    "core-sw1 belongs to the workspace site-a, but site-b is open now. Open site-a first.",
  );
});

// #494: the list still shows the old name while the rename is written.
test("a host renamed while its login was asked for gets no login form", async () => {
  await start();
  let refuse!: (error: string) => void;
  shell.answer("host_login", () => new Promise((_, no) => (refuse = no)));
  find(`[data-item="host"][data-path="${HOST}"]`)!.dispatchEvent(
    new MouseEvent("dblclick", { bubbles: true }),
  );
  await settled();
  setWorkspace(workspaceView(A, [{ id: "edge-sw1.yaml", name: "edge-sw1" }]));
  refuse(`${HOST} not found`);
  await settled();

  expect(document.body.textContent).not.toContain("SSH to ");
  expect(document.body.textContent).toContain(
    "core-sw1 was renamed, moved or deleted meanwhile.",
  );
  inventory.editError = null;
});

test("a login form that opens during the switch closes with it", async () => {
  await startRestored();
  let login!: (login: unknown) => void;
  shell.answer("host_login", () => new Promise((give) => (login = give)));
  find(`[data-item="host"][data-path="${HOST}"]`)!.dispatchEvent(
    new MouseEvent("dblclick", { bubbles: true }),
  );
  let closed!: () => void;
  shell.answer(
    "layout_edit",
    ({ edit }) =>
      new Promise((give) => {
        const done = () => give({ layout: layout(9, []), created: null });
        if ((edit as { kind: string }).kind === "closeTab") closed = done;
        else done();
      }),
  );
  // The core has the other one open, and the tabs of this one close.
  await switchToB();
  login({ kind: "prompt" });
  await settled();
  closed();
  await settled();

  expect(document.body.textContent).not.toContain("SSH to ");
  expect(notice()).toContain(
    "Closed with the workspace site-a: the closed tab core-sw1, the login form " +
      "of core-sw1. They belonged to site-a",
  );
});

/** What a session window asks this one for the host of `workspace`. */
const asked = (workspace: string, kind: string) => ({
  kind,
  reason: "the agent holds no key it takes",
  record: null,
  workspace,
  host: HOST,
});

test("a session window's request for a workspace left does nothing here", async () => {
  await start();
  await switchToB();

  for (const kind of ["passwordLogin", "connect", "systemSsh", "details"]) {
    await shell.emit("main-window-request", asked(A, kind));
    await settled();
    expect(document.body.textContent, kind).toContain(
      "core-sw1.yaml belongs to the workspace site-a, but site-b is open now. " +
        "Open site-a first.",
    );
    inventory.editError = null;
    await settled();
  }

  expect(shell.called("host_login")).toEqual([]);
  expect(shell.called("session_open")).toEqual([]);
  expect(document.body.textContent).not.toContain("SSH to ");
});

test("nor does one asked before the switch and answered after it", async () => {
  await start();
  let login!: (login: unknown) => void;
  shell.answer("host_login", () => new Promise((give) => (login = give)));
  await shell.emit("main-window-request", asked(A, "passwordLogin"));
  await settled();
  expect(shell.called("host_login")[0].args.workspace).toBe(A);
  await switchToB();

  login({ kind: "prompt" });
  await settled();

  expect(document.body.textContent).not.toContain("SSH to ");
  expect(document.body.textContent).toContain(
    "core-sw1 belongs to the workspace site-a, but site-b is open now.",
  );
});

/** A session whose snippet asks for its variable; what the session gets. */
async function askedForVlan() {
  const events = await sentSnippet({ kind: "missing", names: ["vlan"] });
  expect(find("[data-snippet-variables]")).not.toBeNull();
  return events;
}

/** A session a snippet is sent to, which the shell answers with
 * `expansion`. */
async function sentSnippet(expansion: unknown) {
  const snippet = {
    name: "Show VLAN",
    group: null,
    text: "show vlan {{vlan}}",
  };
  shell.answer("workspace_restore", () => ({
    ...view(A),
    snippets: [snippet],
  }));
  await start("snippets");
  shell.answer("snippet_expand", () => expansion);
  shell.answer("layout_edit", () => ({ layout: layout(3, [1]), created: 1 }));
  shell.answer("session_buttons", () => []);
  shell.answer("snippet_buttons", () => []);
  const { record, ...session } = opened(7);
  shell.answer("session_open", () => ({
    ...session,
    record: { ...record, host: HOST, workspace: A },
  }));
  await shell.emit("main-window-request", asked(A, "systemSsh"));
  await settled();
  const [open] = shell.called("session_open");
  const events = sessionEvents(open.args as unknown as SessionChannels);
  events.connected();
  await settled();
  await click('[data-snippet="Show VLAN"]');
  return events;
}

test("a snippet runs on this computer once the user said yes to it", async () => {
  const question = {
    name: "Show VLAN",
    lines: ["show vlan {{vlan}}"],
    digest: "d1",
  };
  await sentSnippet({ kind: "askHere", question });
  expect(find("[data-snippet-here-text]")!.textContent).toBe(
    "show vlan {{vlan}}",
  );
  // Enter by reflex says no.
  expect(document.activeElement).toBe(
    find("[data-snippet-here-answer=cancel]"),
  );
  await click("[data-snippet-here-answer=cancel]");
  expect(find("[data-snippet-here]")).toBeNull();
  expect(shell.called("snippet_approve_here")).toEqual([]);
  expect(shell.called("snippet_expand")).toHaveLength(1);

  await click('[data-snippet="Show VLAN"]');
  shell.answer("snippet_expand", () => ({ kind: "missing", names: ["vlan"] }));
  await click("[data-snippet-here-answer=run]");
  await settled();
  expect(shell.called("snippet_approve_here")[0].args).toEqual({
    workspace: A,
    name: "Show VLAN",
    digest: "d1",
  });
  expect(shell.called("snippet_expand")).toHaveLength(3);
  expect(shell.called("snippet_expand")[2].args.id).toBe(7);
  expect(find("[data-snippet-variables]")).not.toBeNull();
});

test("the question about a snippet closes with its workspace, the session stays", async () => {
  await askedForVlan();

  await switchToB();

  expect(find("[data-snippet-variables]")).toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: the question about the snippet Show VLAN.",
  );
  expect(find('[data-tab="1"]')).not.toBeNull();
});

test.each(["cancel", "send"])(
  "a login question under a snippet's variables has the keyboard after %s (#656)",
  async (answer) => {
    const events = await askedForVlan();
    const vlan = find<HTMLInputElement>("[data-variable=vlan]")!;
    expect(document.activeElement).toBe(vlan);

    // The session connects again, by itself.
    events.waiting(null);
    events.prompt({
      id: 1,
      name: "",
      instructions: "",
      questions: [{ text: "Password: ", echo: false }],
    });
    await settled();
    const password = find("[data-login-prompt] input");
    expect(password).not.toBeNull();
    expect(document.activeElement).toBe(vlan);

    await click(`[data-snippet-variables-${answer}]`);
    expect(find("[data-snippet-variables]")).toBeNull();
    expect(document.activeElement).toBe(password);
  },
);

test("the question about lost comments closes with its workspace, and nothing is saved", async () => {
  await start("hosts");
  shell.answer("snippet_delete", () => {
    throw {
      losesComments: [{ file: "_snippets.yaml", comments: ["# ask Kim"] }],
      askedAt: { root: A, revision: 0 },
    };
  });
  // The window asks while the other workspace is still being read.
  let read!: (workspace: ReturnType<typeof view>) => void;
  shell.answer("workspace_open", () => new Promise((done) => (read = done)));
  await switchToB();
  const deleted = deleteSnippet(rootAt(A), {
    name: "vlan",
    group: null,
    text: "show vlan",
  });
  deleted.catch(() => {});
  await settled();
  expect(find("[data-lost-comments]")).not.toBeNull();

  read(view(B));
  await settled();

  expect(find("[data-lost-comments]")).toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: the question whether a comment from _snippets.yaml may go.",
  );
  await expect(deleted).rejects.toContain("Nothing was saved");
  expect(shell.called("comments_let_go")).toEqual([]);
});

test("the form of a profile closes with its workspace", async () => {
  await start("credentials");
  await click('[data-profile="admin"] [data-profile-edit]');
  expect(find("[data-credentials-form]")?.textContent).toBe("Edit admin");

  await switchToB();

  expect(find("[data-credentials-form]")).toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: “Edit admin” in Logins.",
  );
  // And what the view does now is for the one open.
  await click('[data-profile="admin"] [data-profile-edit]');
  shell.answer("profile_save", () => PROFILES);
  find<HTMLFormElement>("[data-side-view=credentials] form")!.dispatchEvent(
    new SubmitEvent("submit", { cancelable: true, bubbles: true }),
  );
  await settled();
  expect(shell.called("profile_save")[0].args.workspace).toBe(B);
});

test("a form with something typed is asked about before the switch", async () => {
  await start("credentials");
  await click('[data-profile="admin"] [data-profile-edit]');
  const field = "[name=profile-username]";
  find<HTMLInputElement>(field)!.value = "someone";
  find(field)!.dispatchEvent(new Event("input", { bubbles: true }));
  await settled();

  await chooseB();
  const question = find("[data-confirm-switch]")!;
  expect(question.textContent!.replace(/\s+/g, " ")).toContain(
    "“Edit admin” in Logins is not saved; switching closes it and drops what you typed.",
  );
  expect(document.activeElement).toBe(find("[data-switch=cancel]"));
  await click("[data-switch=cancel]");
  expect(shell.called("workspace_open")).toEqual([]);
  expect(find<HTMLInputElement>(field)!.value).toBe("someone");
});

test("a job is asked about once something is entered for it", async () => {
  const subject = addDraft({
    workspace: rootAt(A),
    kind: "file",
    target: { kind: "folder", path: "" },
    label: "lab",
    planned: null,
  });
  const tab = {
    ...layout(1, [1]),
    kinds: { "1": { kind: "view", view: "job", subject } },
  } as unknown as Layout;
  shell.answer("layout_reset", () => tab);
  // A focus activates its pane: the layout shown stays.
  shell.answer("layout_edit", () => ({ layout: tab, created: null }));
  await start();
  const field = "[data-view=job] [name=job-file]";
  await expect.poll(() => find(field), { timeout: 4_000 }).not.toBeNull();
  find<HTMLInputElement>(field)!.value = "/images/new.bin";
  find(field)!.dispatchEvent(new Event("input", { bubbles: true }));
  await settled();

  await chooseB();
  expect(
    find("[data-confirm-switch]")!.textContent!.replace(/\s+/g, " "),
  ).toContain(
    "What you entered for the job “Send file to lab” is not saved; switching closes it and drops what you typed.",
  );
  await click("[data-switch=cancel]");
  expect(shell.called("workspace_open")).toEqual([]);

  // As it was, there is nothing to ask about.
  find<HTMLInputElement>(field)!.value = "";
  find(field)!.dispatchEvent(new Event("input", { bubbles: true }));
  await settled();
  await click(`[data-workspace="${B}"]`);
  expect(find("[data-confirm-switch]")).toBeNull();
});

test("the form of a highlight rule closes with its workspace, its tab stays", async () => {
  const tab = {
    ...layout(1, [1]),
    kinds: { "1": { kind: "view", view: "highlights", subject: null } },
  } as unknown as Layout;
  shell.answer("layout_reset", () => tab);
  shell.answer("workspace_restore", () => ({
    ...view(A),
    highlight_rules: [
      {
        rule: { name: "down", pattern: "down", color: "red", enabled: true },
        source: "workspace",
        problem: null,
      },
    ],
  }));
  await start();
  await click("[data-rule=edit]");
  expect(find("[data-rule-form]")).not.toBeNull();

  await switchToB();

  expect(find("#highlights-title")).not.toBeNull();
  expect(find("[data-rule-form]")).toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: the form for the highlight rule down.",
  );
});

test("the jump host picked for a quick connection goes with its workspace", async () => {
  await start();
  const jump = () => find<HTMLSelectElement>("[name=jump-host]")!;
  jump().value = HOST;
  jump().dispatchEvent(new Event("change", { bubbles: true }));
  await settled();

  await switchToB();

  // The other workspace has a host of that id too.
  expect(jump().options).toHaveLength(2);
  expect(jump().value).toBe("");
  expect(notice()).toContain(
    "Closed with the workspace site-a: the jump host core-sw1 in Quick connect.",
  );
});

test("of two folders chosen, the one chosen last is opened", async () => {
  // The first is on a server that takes its time to say what it holds.
  const looked = pending<string>();
  shell.answer("workspace_restore", () => null);
  shell.answer("workspaces_list", () => [
    { path: A, name: "site-a", open: false, available: true },
    { path: B, name: "site-b", open: false, available: true },
  ]);
  shell.answer("workspace_folder_kind", ({ path }) =>
    path === A ? looked.promise : "workspace",
  );
  await start();
  await click(`[data-welcome-workspace="${A}"]`);

  await switchToB();
  expect(inventory.workspace?.root).toBe(B);

  looked.resolve("other");
  await settled();
  expect(find("[data-confirm-open-folder]")).toBeNull();
  expect(shell.called("workspace_open")).toHaveLength(1);
});

test("a switch that closes nothing says nothing", async () => {
  await start();

  await switchToB();

  expect(notice()).toBeUndefined();
});

test("a password login asked for in a session window says why the saved one is not used", async () => {
  await start();
  const why = "your organisation requires the vault, and it is off";
  shell.answer("host_login", () => ({ kind: "withheld", profile: "lab", why }));
  await shell.emit("main-window-request", asked(A, "passwordLogin"));
  await settled();

  expect(find("[data-login-withheld]")!.textContent).toContain(
    `The credential profile lab is not used: ${why}.`,
  );
  expect(find("[data-credentials-hint]")).toBeNull();
});

test("the last workspace, reopened late, does not replace the one opened meanwhile", async () => {
  const late = pending<ReturnType<typeof view> | null>();
  shell.answer("workspace_restore", () => late.promise);
  await start();
  await chooseB();
  expect(inventory.workspace?.root).toBe(B);

  late.resolve(null);
  await settled();
  expect(inventory.workspace?.root).toBe(B);
});

test("the question about closing a tab goes with it, and the shortcuts work again", async () => {
  shell.answer("layout_connect_restored", () => ({
    released: [1],
    leftProduction: 0,
  }));
  shell.answer("session_open", () => opened(7));
  shell.answer("session_buttons", () => []);
  shell.answer("snippet_buttons", () => []);
  await startRestored();
  await click("[data-closed-connect]");
  const [open] = shell.called("session_open");
  sessionEvents(open.args as unknown as SessionChannels).connected();
  await settled();
  await click("[data-tab-close]");
  expect(find("[data-confirm=cancel]")).not.toBeNull();

  await shell.emit("layout-changed", layout(50, []));
  await settled();
  window.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "k",
      code: "KeyK",
      ctrlKey: true,
      bubbles: true,
    }),
  );
  await settled();
  expect(find("[name=palette-query]")).not.toBeNull();
});
