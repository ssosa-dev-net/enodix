// The main window under the organisation's policy (#176): it asks for it as
// it starts and after each change, shows what is wrong with it, and has the
// update check follow it at once.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import App from "./App.svelte";
import { policy, type PolicyRule, type PolicyView } from "./lib/policy.svelte";
import { updates } from "./lib/updates.svelte";
import { fakeShell, pending, settle, type FakeShell } from "./test/shell";

// jsdom lays nothing out: the shown tab scrolls into view as a no-op.
Element.prototype.scrollIntoView = () => {};

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;

const OFFER = {
  kind: "available",
  version: "9.0.0",
  current: "0.9.0",
  notes: null,
  published: null,
  page: null,
  action: "install",
};
const NO_CHECK = {
  kind: "forbidden",
  reason: "Your organisation installs updates of this program.",
};

/** A policy whose update check is `rule`, saying `notices`. */
function view(rule: PolicyRule | null, notices: string[] = []): PolicyView {
  return {
    report: {
      set: rule !== null || notices.length > 0,
      file: "/etc/enodix/policy.yaml",
      groupPolicy: null,
      settings: rule
        ? [
            {
              setting: "update_check",
              title: "Update check",
              rule,
              explanation: "",
              source: "file",
            },
          ]
        : [],
      notApplied: [],
      fullyApplied: notices.length === 0,
      notices,
      alsoChangeableBy: [],
      readAtMs: null,
    },
    preferences: [],
    settings: [],
  };
}

beforeEach(() => {
  shell = fakeShell();
  // What the window reads as it starts: nothing to show.
  for (const list of [
    "config_backed_up",
    "data_notices",
    "jobs_live",
    "script_session_grants",
    "script_session_questions",
    "session_windows_list",
    "workspaces_list",
  ])
    shell.answer(list, () => []);
  shell.answer("profiles_list", () => ({
    profiles: [],
    missing: [],
    secrets: [],
    proxy_logins: [],
    needs_vault: false,
    no_keychain: null,
  }));
  shell.answer("layout_reset", () => ({
    root: { kind: "pane", id: 1, tabs: [], active: null },
    activePane: 1,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: {},
    labels: {},
    revision: 1,
  }));
  shell.answer("workspace_restore", () => null);
  shell.answer("update_check_automatic", () => OFFER);
});

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  policy.view = null;
  updates.status = null;
});

async function show() {
  shown = mount(App, { target: document.body });
  await settle();
  flushSync();
}

/** The policy is now what `answer` says, and the window is told. */
async function changes(answer: PolicyView) {
  shell.answer("policy_get", () => answer);
  await shell.emit("policy-changed", null);
  await settle();
  flushSync();
}

const offer = () => document.querySelector("[data-update-version]");
const checks = () => shell.called("update_check_automatic").length;

test("a policy that forbids updates takes an offer away, and one that goes brings it back", async () => {
  shell.answer("policy_get", () => view(null));
  await show();
  expect(offer()).not.toBeNull();
  expect(checks()).toBe(1);

  shell.answer("update_check_automatic", () => NO_CHECK);
  await changes(view("forbidden"));
  expect(checks()).toBe(2);
  expect(offer()).toBeNull();

  // A change of something else asks for no check.
  await changes(view("forbidden", ["Something is wrong."]));
  expect(checks()).toBe(2);

  shell.answer("update_check_automatic", () => OFFER);
  await changes(view(null));
  expect(checks()).toBe(3);
  expect(offer()).not.toBeNull();
});

test("a check on its way when the policy came does not bring an offer back", async () => {
  const slow = pending<unknown>();
  shell.answer("policy_get", () => view(null));
  shell.answer("update_check_automatic", () => slow.promise);
  await show();
  shell.answer("update_check_automatic", () => NO_CHECK);
  await changes(view("forbidden"));
  slow.resolve(OFFER);
  await settle();
  flushSync();
  expect(updates.status?.kind).toBe("forbidden");
  expect(updates.busy).toBe(false);
  expect(offer()).toBeNull();
});

test("what is wrong with the policy shows among the bottom notices", async () => {
  const wrong = "Your organisation's policy cannot be read.";
  shell.answer("policy_get", () => view(null, [wrong]));
  await show();
  const notice = document.querySelector(
    "[data-bottom-notices] [data-policy-notice]",
  );
  expect(notice?.textContent).toContain(wrong);
  // Under a policy from the start, the check at start is the only one.
  expect(checks()).toBe(1);
});
