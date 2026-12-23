// The main window on a switch to another workspace (#518). Both have a host
// `core-sw1.yaml` and a profile `admin`, for other devices: what was open
// for the first one closes with it, a notice says what and why, and what is
// sent meanwhile names the workspace it was made for.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import App from "./App.svelte";
import { leftBehind } from "./lib/leftBehind.svelte";
import { setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { preferences, type SideView } from "./lib/preferences.svelte";
import { fakeShell, settle, type FakeShell } from "./test/shell";
import { workspaceView } from "./test/workspace";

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
  expect(shell.called("workspace_open").at(-1)?.args.path).toBe(B);
}

const notice = () =>
  find("[data-left-behind]")?.textContent?.replace(/\s+/g, " ").trim();

test("the closed tabs of a restored layout close with their workspace", async () => {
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
    dropped: 0,
  }));
  await start();
  await click("[data-layout-restore]");
  expect(shell.called("layout_restore")[0].args.workspace).toBe(A);
  expect(find("[data-connect-all]")).not.toBeNull();

  await switchToB();

  expect(shell.called("layout_edit").map((call) => call.args.edit)).toEqual([
    { kind: "closeTab", tab: 1 },
  ]);
  expect(find("[data-connect-all]")).toBeNull();
  expect(find("[data-closed-tab]")).toBeNull();
  expect(notice()).toBe(
    "Closed with the workspace site-a: the closed tab core-sw1. It was for the " +
      "hosts and logins of site-a, not those of site-b. Open site-a again to go " +
      "on there.",
  );
  await click("[data-left-behind-dismiss]");
  expect(notice()).toBeUndefined();
});

test("Connect all names the workspace whose tabs it connects", async () => {
  shell.answer("layout_offer", () => ({ tabs: 1, panes: 1, names: ["r"] }));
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
    dropped: 0,
  }));
  shell.answer("layout_connect_restored", () => {
    throw "this belongs to the workspace site-a, but site-b is open now";
  });
  await start();
  await click("[data-layout-restore]");
  // The core has another one open: a switch this page does not show yet.
  await click("[data-connect-all]");

  expect(shell.called("layout_connect_restored")[0].args.workspace).toBe(A);
  expect(shell.called("session_open")).toEqual([]);
  expect(document.body.textContent).toContain(
    "The tabs could not be connected: this belongs to the workspace site-a",
  );
});

/** Opens the login form of the host, as a double click on it does. */
async function askForLogin() {
  shell.answer("host_login", () => ({ kind: "prompt" }));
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

test("the form of a profile closes with its workspace", async () => {
  await start("credentials");
  await click('[data-profile="admin"] [data-profile-edit]');
  expect(find("[data-credentials-form]")?.textContent).toBe("Edit admin");

  await switchToB();

  expect(find("[data-credentials-form]")).toBeNull();
  expect(notice()).toContain(
    "Closed with the workspace site-a: “Edit admin” in Credentials.",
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

test("a switch that closes nothing says nothing", async () => {
  await start();

  await switchToB();

  expect(notice()).toBeUndefined();
});
