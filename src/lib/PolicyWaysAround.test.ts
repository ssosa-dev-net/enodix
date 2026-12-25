// What the window shows where the administrator's policy (#176) closes a way
// around the network's own rules: agent forwarding, port forwards, shared
// logins to jump hosts and the temporary servers. What the policy does is
// the core's (`tests/policy_ways_around.rs`).

import { flushSync, mount, unmount, type Component } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ForwardsSetting from "./ForwardsSetting.svelte";
import FtpPanel from "./FtpPanel.svelte";
import { inventory } from "./inventory.svelte";
import {
  policy,
  type Held,
  type PolicyRule,
  type PolicySetting,
  type PolicyView,
} from "./policy.svelte";
import { preferences } from "./preferences.svelte";
import PreferencesView from "./PreferencesView.svelte";
import { ENDED_TEXT } from "./serve";
import SftpPanel from "./SftpPanel.svelte";
import TftpPanel from "./TftpPanel.svelte";
import type { Settings } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

const NOTE = "Set by your organisation";

/** The window has a policy with this rule, and what it holds of the user's
 * or a workspace's settings. */
function under(
  setting: PolicySetting,
  rule: PolicyRule,
  held: { preferences?: Held[]; settings?: Held[] } = {},
) {
  const view: PolicyView = {
    report: {
      set: true,
      file: "/etc/policy.yaml",
      groupPolicy: null,
      settings: [
        { setting, title: setting, rule, explanation: "", source: "file" },
      ],
      notApplied: [],
      fullyApplied: true,
      notices: [],
      alsoChangeableBy: [],
      readAtMs: 1_797_000_000_000,
    },
    preferences: held.preferences ?? [],
    settings: held.settings ?? [],
  };
  shell.answer("policy_get", () => view);
  policy.view = view;
}

let shell: FakeShell;
let mounted: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
  shell.answer("preferences_save", (args) => args.preferences);
  inventory.workspace = workspaceView("/ws");
});

afterEach(async () => {
  for (const component of mounted) await unmount(component);
  mounted = [];
  document.body.innerHTML = "";
  policy.view = null;
  inventory.workspace = null;
  preferences.current.shareJumpHosts = true;
  preferences.current.jumpHostGraceMinutes = 5;
});

async function show<P extends Record<string, unknown>>(
  component: Component<P>,
  props: P,
) {
  mounted.push(mount(component, { target: document.body, props }));
  await settle();
  flushSync();
}

const find = <E extends HTMLElement = HTMLElement>(selector: string) =>
  document.querySelector<E>(selector);
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim() ?? "";
const sharing = () =>
  find<HTMLSelectElement>("[name=preference-shared-jumps]")!;

test("forwards say that none opens here, and the shared files can be changed", async () => {
  const note =
    "Your organisation does not allow port forwards: none of them opens on this computer";
  under("port_forwards", "forbidden", {
    settings: [
      {
        field: "forwards",
        setting: "port_forwards",
        value: false,
        overrides: true,
        note,
      },
    ],
  });
  shell.answer("own_forwards_list", () => ({ now: null, forwards: [] }));
  await show(ForwardsSetting, {
    item: { kind: "folder" as const, path: "Site" },
    settings: {
      forwards: [{ name: "web", forward: "L 8443:r1:443" }],
    } as Settings,
    effective: null,
    onchange: async () => {},
  });
  expect(text("[data-held=port_forwards]")).toBe(`${note}.`);
  expect(find<HTMLInputElement>("[data-forward-input=web]")!.disabled).toBe(
    false,
  );
});

test("sharing jump host logins is locked off, and the user's own choice is kept", async () => {
  under("shared_jump_logins", "forbidden", {
    preferences: [
      {
        field: "shareJumpHosts",
        setting: "shared_jump_logins",
        value: false,
        overrides: true,
        note: NOTE,
      },
    ],
  });
  await show(PreferencesView, {});
  expect([sharing().value, sharing().disabled]).toEqual(["never", true]);
  expect(text("[data-held=shared_jump_logins]")).toBe(NOTE);
  expect(sharing().getAttribute("aria-describedby")).toBe(
    find("[data-held=shared_jump_logins]")!.id,
  );
  expect(preferences.current.shareJumpHosts).toBe(true);
});

test("where a login is shared for less long, no longer time is offered", async () => {
  preferences.current.jumpHostGraceMinutes = 60;
  const note = "Your organisation lets a login serve new tabs for 30 minutes";
  under("shared_jump_login_minutes", "set", {
    preferences: [
      {
        field: "jumpHostGraceMinutes",
        setting: "shared_jump_login_minutes",
        value: 30,
        overrides: true,
        note,
        atMost: 30,
      },
    ],
  });
  await show(PreferencesView, {});
  expect([sharing().value, sharing().disabled]).toEqual(["30", false]);
  expect([...sharing().options].map((option) => option.value)).toEqual([
    "never",
    "0",
    "1",
    "5",
    "10",
    "30",
  ]);
  expect(text("[data-held=shared_jump_login_minutes]")).toBe(note);
  expect(document.body.textContent).not.toContain("12 hours at most");

  // Fewer are the user's to choose.
  sharing().value = "10";
  sharing().dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  expect(preferences.current.jumpHostGraceMinutes).toBe(10);
});

const ADDRESS = { address: "127.0.0.1", interface: "lo", facesADevice: false };
const OFFER = {
  addresses: [ADDRESS],
  suggested: "127.0.0.1",
  devices: [],
  port: 6969,
  passivePorts: { first: 50000, last: 50010 },
  minutes: 30,
  maxMinutes: 120,
  maxUpload: 1,
  maxTotalUpload: 1,
  maxUploadFiles: 1,
};

test.each([
  ["tftp", TftpPanel],
  ["sftp", SftpPanel],
  ["ftp", FtpPanel],
] as const)("the %s server cannot be started", async (kind, panel) => {
  shell.answer(`${kind}_offer`, () => OFFER);
  shell.answer(`${kind}_status`, () => null);
  const start = () => find<HTMLButtonElement>(`[data-${kind}-start]`)!.disabled;
  await show(panel, { onclose: () => {} });
  expect(start()).toBe(false);
  expect(find("[data-held]")).toBeNull();

  under("temporary_servers", "forbidden");
  flushSync();
  expect(start()).toBe(true);
  expect(text("[data-held=temporary_servers]")).toBe(
    "Your organisation does not allow the temporary servers.",
  );
});

test("a server that the policy stopped says so", () => {
  expect(ENDED_TEXT.notAllowed).toContain("your organisation");
});
