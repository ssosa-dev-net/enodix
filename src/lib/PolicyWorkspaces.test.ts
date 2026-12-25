// What the window shows where the administrator's policy (#176) decides what
// a workspace may start and where one is opened from. What the policy does is
// the core's (`tests/policy_workspaces.rs`); the job tab's part is in
// `JobTab.test.ts`.

import { mount, unmount, type Component } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import PolicySection from "./PolicySection.svelte";
import { policy, type Held, type PolicyView } from "./policy.svelte";
import SettingsPanel from "./SettingsPanel.svelte";
import Welcome from "./Welcome.svelte";
import WorkspacesDialog from "./WorkspacesDialog.svelte";
import type { Settings } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let shell: FakeShell;
let mounted: ReturnType<typeof mount> | null = null;

function under(
  settings: Partial<PolicyView["report"]["settings"][number]>[],
  held: Held[] = [],
) {
  const view = {
    report: {
      set: true,
      file: "/etc/enodix/policy.yaml",
      groupPolicy: null,
      settings,
      notApplied: [],
      fullyApplied: true,
      notices: [],
      alsoChangeableBy: [],
      readAtMs: null,
    },
    preferences: [],
    settings: held,
  } as unknown as PolicyView;
  shell.answer("policy_get", () => view);
  shell.answer("policy_held_settings", () => held);
  policy.view = view;
}

async function show<P extends Record<string, unknown>>(
  component: Component<P>,
  props: P,
) {
  if (mounted) await unmount(mounted);
  document.body.innerHTML = "";
  mounted = mount(component, { target: document.body, props });
  await settle();
}

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  null;

beforeEach(() => {
  shell = fakeShell();
  shell.answer("workspaces_list", () => []);
  shell.answer("serial_ports", () => []);
  inventory.workspace = workspaceView("/ws");
});

afterEach(async () => {
  if (mounted) await unmount(mounted);
  mounted = null;
  document.body.innerHTML = "";
  policy.view = null;
  inventory.workspace = null;
});

const FOLDERS = ["C:\\Network", "\\\\files\\network"];
const ONLY = {
  setting: "workspace_folders",
  title: "Workspace folders",
  rule: "set",
  values: FOLDERS,
  explanation: "About it.",
} as const;

test("the folders workspaces are opened from are said where one is chosen", async () => {
  const dialog = {
    onswitch: async () => null,
    onopen: async () => null,
    onclose: () => {},
  };
  const welcome = {
    name: "app",
    ...dialog,
    onconnect: () => {},
    onserial: () => {},
    onlocal: () => {},
  };
  const said =
    "Your organisation allows workspaces in these folders only: C:\\Network, \\\\files\\network";
  const note = "[data-held=workspace_folders]";
  under([ONLY]);
  await show(WorkspacesDialog, dialog);
  expect(text(note)).toBe(said);
  await show(Welcome, welcome);
  expect(text(note)).toBe(said);

  policy.view = null;
  await show(WorkspacesDialog, dialog);
  expect(text(note)).toBeNull();
});

test("Preferences lists each of the folders", async () => {
  under([ONLY]);
  await show(PolicySection, {});
  const values = document.querySelectorAll(
    "[data-policy-setting=workspace_folders] [data-policy-value]",
  );
  expect([...values].map((value) => value.textContent)).toEqual(FOLDERS);
});

test("a proxy command says that it does not run here, and the shared files can be changed", async () => {
  const note =
    "Your organisation does not allow proxy commands: a host behind one is not reached from this computer";
  under(
    [{ setting: "proxy_commands", title: "Proxy commands", rule: "forbidden" }],
    [
      {
        field: "proxy_command",
        setting: "proxy_commands",
        value: false,
        overrides: true,
        note,
      },
    ],
  );
  const command = "relay %h %p";
  await show(SettingsPanel, {
    item: { kind: "host" as const, id: "r1.yaml" },
    settings: {
      proxy_command: command,
      forwards: [],
      tags: [],
      serial: {},
    } as unknown as Settings,
    effective: null,
    hostIds: [],
    part: "connection" as const,
    onchange: async () => {},
  });
  expect(text("[data-setting=proxy_command] [data-held]")).toBe(note);
  const field = document.querySelector<HTMLInputElement>(
    "[name=setting-proxy_command]",
  )!;
  expect([field.disabled, field.value]).toEqual([false, command]);
});
