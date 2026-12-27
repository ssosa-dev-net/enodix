// The administrator's policy as the window shows it (#176): "Set by your
// organisation" in Preferences, the controls it locks and the notice that
// stays. What a policy means and does is the core's (`tests/policy.rs`,
// `tests/policy_enforcement.rs`); this checks what is shown of its answer,
// and that nothing it decides is saved as the user's own.

import { flushSync, mount, unmount, type Component } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { editSettingOf, inventory } from "./inventory.svelte";
import {
  followPolicy,
  policy,
  type PolicyReport,
  type PolicyRule,
  type PolicyView,
} from "./policy.svelte";
import LogSettingsSection from "./LogSettings.svelte";
import type { LogSettings } from "./logs";
import PolicyNotice from "./PolicyNotice.svelte";
import { preferences } from "./preferences.svelte";
import PreferencesView from "./PreferencesView.svelte";
import QuickConnect from "./QuickConnect.svelte";
import SettingsPanel from "./SettingsPanel.svelte";
import { updates } from "./updates.svelte";
import type { EffectiveSettings, Settings } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

const FILE = "C:\\Program Files\\enodix policy\\policy.yaml";
const NOTE = "Set by your organisation";
const TURNED_ON =
  "This workspace turns it on; your organisation does not allow it";
const TURNED_OFF = "This workspace turns it off; your organisation requires it";

const NO_REPORT: PolicyReport = {
  set: false,
  file: null,
  groupPolicy: null,
  settings: [],
  notApplied: [],
  fullyApplied: true,
  notices: [],
  alsoChangeableBy: [],
  readAtMs: 1_797_000_000_000,
};
const NONE: PolicyView = { report: NO_REPORT, preferences: [], settings: [] };

/** The shell's answer for a policy with these rules. */
function view(
  rules: { legacy?: PolicyRule; updates?: PolicyRule },
  report: Partial<PolicyReport> = {},
): PolicyView {
  const settings: PolicyReport["settings"] = [];
  if (rules.legacy)
    settings.push({
      setting: "legacy_crypto",
      title: "Outdated algorithms",
      rule: rules.legacy,
      explanation: "SSH connections use modern algorithms only.",
      source: "file",
    });
  if (rules.updates)
    settings.push({
      setting: "update_check",
      title: "Update check",
      rule: rules.updates,
      explanation: "About the check.",
      source: "file",
    });
  const required = rules.updates === "required";
  return {
    report: { ...NO_REPORT, set: true, file: FILE, settings, ...report },
    preferences: rules.updates
      ? [
          {
            field: "checkForUpdates",
            setting: "update_check",
            value: required,
            overrides: !required,
            note: NOTE,
          },
        ]
      : [],
    settings: rules.legacy
      ? [
          {
            field: "legacy_crypto",
            setting: "legacy_crypto",
            value: false,
            overrides: false,
            note: NOTE,
          },
        ]
      : [],
  };
}

let shell: FakeShell;
let mounted: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
  shell.answer("preferences_save", (args) => args.preferences);
  shell.answer("serial_ports", () => []);
  // As the core notes it (`Policy::held_settings`).
  shell.answer("policy_held_settings", ({ settings }) => {
    const applied = settings as Partial<Settings>;
    return (policy.view?.settings ?? []).map((held) => {
      const [overrides, note] =
        held.field === "logging"
          ? [applied.logging === false, TURNED_OFF]
          : [applied[held.field as "legacy_crypto"] === true, TURNED_ON];
      return { ...held, overrides, note: overrides ? note : NOTE };
    });
  });
  preferences.current.checkForUpdates = true;
  preferences.current.logFolder = "";
  preferences.current.logSyslog = "";
});

afterEach(async () => {
  for (const component of mounted) await unmount(component);
  mounted = [];
  document.body.innerHTML = "";
  policy.view = null;
  updates.build = null;
  updates.status = null;
  inventory.dialog = null;
});

/** The policy the shell answers from now on, as this window has it. */
async function under(answer: PolicyView) {
  shell.answer("policy_get", () => answer);
  await followPolicy();
}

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
const input = (name: string) => find<HTMLInputElement>(`[name="${name}"]`)!;

// ---- Preferences ----

test("without a policy Preferences is as it always was", async () => {
  await under(NONE);
  await show(PreferencesView, {});
  expect(find("[data-policy]")).toBeNull();
  expect(find("[data-held]")).toBeNull();
  const check = input("preference-check-for-updates");
  expect([check.checked, check.disabled]).toEqual([true, false]);
  expect(find<HTMLButtonElement>("[data-update-check-now]")!.disabled).toBe(
    false,
  );
});

test("Preferences lists what the organisation has set and where from", async () => {
  await under(
    view(
      { legacy: "forbidden", updates: "required" },
      {
        notApplied: [
          {
            kind: "unknownKey",
            source: "file",
            key: "legacy_cripto",
            line: 5,
            what: "unknown setting",
          },
        ],
        alsoChangeableBy: ["CORP\\Server Admins"],
      },
    ),
  );
  await show(PreferencesView, {});
  expect(text("[data-settings-section=organisation] h3")).toBe(NOTE);
  expect(text("[data-policy-setting=legacy_crypto]")).toContain("forbidden");
  expect(text("[data-policy-setting=update_check]")).toContain("required");
  expect(text("[data-policy-not-applied=unknownKey]")).toBe(
    "legacy_cripto unknown setting (line 5)",
  );
  expect(text("[data-policy-changeable-by]")).toContain("CORP\\Server Admins");
  expect(text("[data-policy-file]")).toBe(FILE);
  expect(find("[data-policy-problem]")).toBeNull();
});

/** Which of two sources decides is only said where there are two. */
test("Preferences says what comes from Group Policy", async () => {
  const key = "HKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\enodix";
  const from = () =>
    text("[data-policy]")
      .replace(/\s+/g, " ")
      .match(/From .*/)?.[0];
  const { report } = view({ legacy: "forbidden", updates: "required" });
  const settings: PolicyReport["settings"] = [
    { ...report.settings[0], source: "group_policy" },
    report.settings[1],
  ];
  const notApplied: PolicyReport["notApplied"] = [
    {
      kind: "unknownKey",
      source: "group_policy",
      key: "log_colour",
      line: null,
      what: "unknown setting",
    },
  ];
  await under(
    view({}, { groupPolicy: key, settings, notApplied, readAtMs: null }),
  );
  await show(PreferencesView, {});
  expect(from()).toBe(`From Group Policy (${key}) and ${FILE}.`);
  const decided = (setting: string) =>
    text(`[data-policy-setting=${setting}]`).trim();
  expect(decided("legacy_crypto")).toMatch(/\(Group Policy\)$/);
  expect(decided("update_check")).toMatch(/\(policy file\)$/);
  expect(text("[data-policy-not-applied]").trim()).toBe(
    "log_colour unknown setting (Group Policy)",
  );

  await under(
    view(
      {},
      {
        file: null,
        groupPolicy: key,
        settings: settings.slice(0, 1),
        notApplied,
        readAtMs: null,
      },
    ),
  );
  expect(from()).toBe(`From Group Policy (${key}).`);
  expect(decided("legacy_crypto")).toMatch(/algorithms only\.$/);
});

test("a policy that is not in order says why in Preferences", async () => {
  const notice = "Your organisation's policy has a mistake.";
  await under(view({}, { fullyApplied: false, notices: [notice] }));
  await show(PreferencesView, {});
  expect(text("[data-policy=not-applied] [data-policy-problem]")).toBe(notice);
  expect(text("[data-policy]")).toContain("decides nothing");
});

test("a forbidden update check is locked off, and the user's own choice is kept", async () => {
  await under(view({ updates: "forbidden" }));
  updates.status = {
    kind: "forbidden",
    reason: "Your organisation installs updates of this program.",
  };
  await show(PreferencesView, {});
  const check = input("preference-check-for-updates");
  expect([check.checked, check.disabled]).toEqual([false, true]);
  expect(text("[data-held=update_check]")).toBe(NOTE);
  expect(check.getAttribute("aria-describedby")).toBe(
    find("[data-held=update_check]")!.id,
  );
  expect(find<HTMLButtonElement>("[data-update-check-now]")!.disabled).toBe(
    true,
  );
  expect(text("[data-update-status=forbidden]")).toContain(
    "Your organisation installs updates",
  );

  // Another preference saved: the policy's value does not go with it.
  input("preference-highlighting").click();
  await settle();
  const saved = shell.called("preferences_save").at(-1)!.args
    .preferences as typeof preferences.current;
  expect(saved.checkForUpdates).toBe(true);

  // The policy goes: the user's choice counts and shows again.
  shell.answer("policy_get", () => NONE);
  await shell.emit("policy-changed", null);
  await settle();
  flushSync();
  expect([check.checked, check.disabled]).toEqual([true, false]);
  expect(find("[data-policy]")).toBeNull();
});

test("a required update check is locked on, and can be made at once", async () => {
  preferences.current.checkForUpdates = false;
  await under(view({ updates: "required" }));
  await show(PreferencesView, {});
  const check = input("preference-check-for-updates");
  expect([check.checked, check.disabled]).toEqual([true, true]);
  expect(find<HTMLButtonElement>("[data-update-check-now]")!.disabled).toBe(
    false,
  );
  expect(preferences.current.checkForUpdates).toBe(false);
});

// ---- Legacy crypto ----

test("quick connect shows legacy crypto locked off", async () => {
  await under(view({ legacy: "forbidden" }));
  const onconnect = vi.fn();
  await show(QuickConnect, {
    name: "enodix",
    onconnect,
    onserial: () => {},
    onlocal: () => {},
  });
  const box = input("legacy-crypto");
  expect([box.checked, box.disabled]).toEqual([false, true]);
  expect(text("[data-held=legacy_crypto]")).toBe(NOTE);
  find("form")!.dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  expect(onconnect.mock.calls[0][0]).toMatchObject({ legacyCrypto: false });
});

test("a choice made in quick connect before the policy came does not count", async () => {
  await under(NONE);
  const onconnect = vi.fn();
  await show(QuickConnect, {
    name: "enodix",
    onconnect,
    onserial: () => {},
    onlocal: () => {},
  });
  input("legacy-crypto").click();
  flushSync();
  policy.view = view({ legacy: "forbidden" });
  flushSync();
  expect(input("legacy-crypto").checked).toBe(false);
  find("form")!.dispatchEvent(new SubmitEvent("submit", { cancelable: true }));
  expect(onconnect.mock.calls[0][0]).toMatchObject({ legacyCrypto: false });
});

/** `fields` over settings in which nothing else is set. */
function nothingElse<T extends object>(fields: object): T {
  return new Proxy({ ...fields } as T, {
    get: (target, key) =>
      key in target
        ? target[key as keyof T]
        : key === "then"
          ? undefined
          : null,
  });
}
const lists = {
  web_links: [],
  forwards: [],
  buttons: [],
  tags: [],
  serial: nothingElse({}),
};

async function settingsOf(own: Partial<Settings>, applied: object) {
  const onchange = vi.fn(async () => {});
  await show(SettingsPanel, {
    item: { kind: "host" as const, id: "r1.yaml" },
    settings: nothingElse<Settings>({ ...lists, ...own }),
    effective: nothingElse<EffectiveSettings>({
      ...lists,
      protocol: { value: "ssh", origin: { kind: "default" } },
      ...applied,
    }),
    hostIds: [],
    part: "connection" as const,
    onchange,
  });
  return onchange;
}

test("a host's legacy crypto is locked, saying that the workspace turns it on", async () => {
  await under(view({ legacy: "forbidden" }));
  await settingsOf(
    {},
    {
      legacy_crypto: {
        value: true,
        origin: { kind: "folder", path: "Old" },
      },
    },
  );
  const row = "[data-setting=legacy_crypto]";
  const select = find<HTMLSelectElement>(`${row} select`)!;
  expect(select.disabled).toBe(true);
  expect(select.selectedOptions[0].textContent).toBe("Off");
  expect(text(`${row} [data-held]`)).toBe(TURNED_ON);
  expect(find(`${row} button`)).toBeNull();
  // Any other setting is edited as before.
  expect(find("[data-override=agent_forwarding]")).not.toBeNull();
});

test("a host's agent forwarding is locked in the same way", async () => {
  const forbidden = view({ legacy: "forbidden" });
  forbidden.settings[0].field = "agent_forwarding";
  forbidden.settings[0].setting = "agent_forwarding";
  await under(forbidden);
  await settingsOf({ agent_forwarding: true }, {});
  const row = "[data-setting=agent_forwarding]";
  const select = find<HTMLSelectElement>(`${row} select`)!;
  expect(select.disabled).toBe(true);
  expect(select.selectedOptions[0].textContent).toBe("Off");
  expect(text(`${row} [data-held=agent_forwarding]`)).toBe(TURNED_ON);
});

test("a host's X11 forwarding is locked at off, whichever kind it asks for", async () => {
  const forbidden = view({ legacy: "forbidden" });
  forbidden.settings[0].field = "x11_forwarding";
  forbidden.settings[0].setting = "x11_forwarding";
  await under(forbidden);
  await settingsOf({ x11_forwarding: "full" }, {});
  const row = "[data-setting=x11_forwarding]";
  const select = find<HTMLSelectElement>(`${row} select`)!;
  expect(select.disabled).toBe(true);
  expect(select.selectedOptions[0].textContent).toBe("Off");
  expect(text(`${row} [data-held=x11_forwarding]`)).toBe(NOTE);
});

test("a host that leaves legacy crypto off is locked with the plain note", async () => {
  await under(view({ legacy: "forbidden" }));
  await settingsOf(
    {},
    { legacy_crypto: { value: false, origin: { kind: "default" } } },
  );
  expect(text("[data-setting=legacy_crypto] [data-held]")).toBe(NOTE);
});

test("without a rule for it a host's legacy crypto is edited as before", async () => {
  await under(view({ updates: "forbidden" }));
  await settingsOf({ legacy_crypto: true }, {});
  const select = input("setting-legacy_crypto") as unknown as HTMLSelectElement;
  expect([select.disabled, select.value]).toEqual([false, "on"]);
  expect(find("[data-setting=legacy_crypto] [data-held]")).toBeNull();
});

test("legacy crypto is not written to many hosts at once either", async () => {
  await under(view({ legacy: "forbidden" }));
  editSettingOf(["r1.yaml", "r2.yaml"]);
  const refused = await inventory.dialog!.onconfirm({
    setting: "legacy_crypto",
    value: "on",
  });
  expect(refused).toContain(NOTE);
  expect(shell.called("setting_plan")).toHaveLength(0);
});

// ---- Session logs ----

const FOLDER = "D:\\Session logs";
const SERVER = "tls://logs.example.com:6514";

/** The shell's answer for a policy that decides all of the logs. */
function logsView(): PolicyView {
  const rule = (
    setting: PolicyReport["settings"][number]["setting"],
    value?: string,
  ) => ({
    setting,
    title: setting,
    rule: value === undefined ? ("required" as const) : ("set" as const),
    ...(value === undefined ? {} : { value }),
    explanation: "About it.",
    source: "file" as const,
  });
  const settings = [
    rule("session_logs"),
    rule("log_folder", FOLDER),
    rule("log_syslog", SERVER),
  ];
  const held = { overrides: false, note: NOTE };
  return {
    report: { ...NO_REPORT, set: true, file: FILE, settings },
    preferences: [
      { ...held, field: "logFolder", setting: "log_folder", value: FOLDER },
      { ...held, field: "logSyslog", setting: "log_syslog", value: SERVER },
    ],
    settings: [
      { ...held, field: "logging", setting: "session_logs", value: true },
    ],
  };
}

/** Preferences' section on logs, `root` being where they go. */
async function logSection(root: Partial<LogSettings["root"]>) {
  const settings: LogSettings = {
    defaultFolder: "C:\\logs",
    root: {
      folder: "C:\\logs",
      source: "default",
      problem: null,
      suggestion: null,
      ...root,
    },
    fields: [],
    defaultTemplate: "{date}",
    copies: { folder: null, syslog: null },
    copiesProblem: null,
  };
  shell.answer("log_settings", () => settings);
  shell.answer("log_copy_status", () => settings.copies);
  await show(LogSettingsSection, {});
}

test("Preferences shows the folder and the server the organisation has set", async () => {
  await under(logsView());
  await show(PreferencesView, {});
  expect(text("[data-policy-setting=session_logs]")).toBe("required About it.");
  expect(text("[data-policy-setting=log_folder]")).toBe(`${FOLDER} About it.`);
  expect(text("[data-policy-setting=log_syslog] [data-policy-value]")).toBe(
    SERVER,
  );
});

test("the log folder and the syslog server are locked, and the user's own are kept", async () => {
  preferences.current.logFolder = "E:\\mine";
  preferences.current.logSyslog = "udp://192.0.2.1";
  await under(logsView());
  await logSection({ source: "policy", folder: `${FOLDER}\\anna` });
  const [folder, server] = ["folder", "syslog"].map((name) =>
    input(`preference-log-${name}`),
  );
  expect([folder.value, folder.disabled]).toEqual([FOLDER, true]);
  expect([server.value, server.disabled]).toEqual([SERVER, true]);
  for (const [field, setting] of [
    [folder, "log_folder"],
    [server, "log_syslog"],
  ] as const) {
    expect(text(`[data-held=${setting}]`)).toBe(NOTE);
    expect(field.getAttribute("aria-describedby")).toBe(
      find(`[data-held=${setting}]`)!.id,
    );
  }
  expect(find<HTMLButtonElement>("[data-log-folder-browse]")!.disabled).toBe(
    true,
  );
  expect(text("[data-log-folder-now]")).toContain(
    `${FOLDER}\\anna (your own folder in the one your organisation set)`,
  );
  // The copies stay the user's to choose.
  expect(input("preference-log-copy-folder").disabled).toBe(false);

  // Another preference saved: what the policy says does not go with it.
  const name = input("preference-log-file-name");
  shell.answer("log_file_name_preview", () => ({ example: "x", error: null }));
  name.value = "{host}";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  name.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  const saved = shell.called("preferences_save").at(-1)!.args
    .preferences as typeof preferences.current;
  expect([saved.logFolder, saved.logSyslog]).toEqual([
    "E:\\mine",
    "udp://192.0.2.1",
  ]);

  // The policy goes: asked again where logs go, and unlocked.
  const asked = shell.called("log_settings").length;
  shell.answer("policy_get", () => NONE);
  await shell.emit("policy-changed", null);
  await settle();
  flushSync();
  expect([folder.value, folder.disabled]).toEqual(["E:\\mine", false]);
  expect([server.value, server.disabled]).toEqual(["udp://192.0.2.1", false]);
  expect(shell.called("log_settings").length).toBeGreaterThan(asked);
});

test("a host's logging is locked on, saying that the workspace turns it off", async () => {
  await under(logsView());
  await settingsOf(
    {},
    { logging: { value: false, origin: { kind: "folder", path: "Old" } } },
  );
  const row = "[data-setting=logging]";
  const select = find<HTMLSelectElement>(`${row} select`)!;
  expect(select.disabled).toBe(true);
  expect(select.selectedOptions[0].textContent).toBe("On");
  expect(text(`${row} [data-held]`)).toBe(TURNED_OFF);
  // What logs hold is said, and not to turn them off.
  expect(text(`${row} [data-setting-note]`)).toContain("can contain secrets");
  expect(text(`${row} [data-setting-note]`)).not.toContain("Turn logging off");
});

test("logging is not turned off for many hosts at once either", async () => {
  await under(logsView());
  editSettingOf(["r1.yaml", "r2.yaml"]);
  const refused = await inventory.dialog!.onconfirm({
    setting: "logging",
    value: "off",
  });
  expect(refused).toContain(NOTE);
  expect(shell.called("setting_plan")).toHaveLength(0);
});

// ---- The notice ----

test("what is wrong with the policy stays, and folds out of the way", async () => {
  const wrong = "Your organisation's policy has a mistake. (line 4: a tab)";
  await under(view({}, { fullyApplied: false, notices: [wrong] }));
  await show(PolicyNotice, {});
  expect(text("[data-policy-notice-text]")).toBe(wrong);

  // Folded it still says that there is something; there is no way to
  // dismiss it.
  expect(document.querySelectorAll("[data-policy-notice] button")).toHaveLength(
    1,
  );
  const fold = find<HTMLButtonElement>("[data-policy-notice-fold]")!;
  fold.click();
  flushSync();
  expect(find("[data-policy-notice]")).not.toBeNull();
  expect(find("[data-policy-notice-text]")!.parentElement!.hidden).toBe(true);
  expect(fold.getAttribute("aria-expanded")).toBe("false");

  // Another one shows itself.
  shell.answer("policy_get", () =>
    view({}, { fullyApplied: false, notices: ["Something else."] }),
  );
  await shell.emit("policy-changed", null);
  await settle();
  flushSync();
  expect(text("[data-policy-notice-text]")).toBe("Something else.");
  expect(find("[data-policy-notice-text]")!.parentElement!.hidden).toBe(false);

  // Solved: it goes.
  shell.answer("policy_get", () => view({ legacy: "forbidden" }));
  await shell.emit("policy-changed", null);
  await settle();
  flushSync();
  expect(find("[data-policy-notice]")).toBeNull();
});
