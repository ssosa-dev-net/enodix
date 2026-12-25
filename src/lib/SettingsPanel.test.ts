// The host editor's proxy settings (#127): the proxy a host inherits is
// shown with where it comes from; one the host sets is checked before it is
// saved (a login written in it, an https:// proxy, no port), and saved as
// typed; the proxy login names a secret, offered from the Credentials
// view's secrets. A proxy put in front of a saved login, or a proxy login
// going to another proxy, is said as the core says it (#93).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import SettingsPanel from "./SettingsPanel.svelte";
import type { Item } from "./inventory.svelte";
import { profiles } from "./profiles.svelte";
import {
  addressChangeText,
  type AddressChange,
  type LoginPlace,
} from "./credentials";
import { proxyOf, proxyProblem } from "./proxy";
import type { EffectiveSettings, Settings } from "./workspace";
import { inventory } from "./inventory.svelte";
import { fakeShell, settle } from "../test/shell";
import { workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  inventory.workspace = null;
  if (component) unmount(component);
  component = null;
  profiles.view.secrets = [];
});

/** `fields` over settings in which nothing else is set. */
function nothingElse<T extends object>(fields: Partial<T>, lists: object): T {
  return new Proxy({ ...lists, ...fields } as T, {
    get: (target, key) =>
      key in target
        ? target[key as keyof T]
        : key === "then"
          ? undefined
          : null,
  });
}

const own = (fields: Partial<Settings>) =>
  nothingElse<Settings>(fields, {
    web_links: [],
    forwards: [],
    buttons: [],
    serial: nothingElse({}, {}),
  });

const effective = (fields: Partial<EffectiveSettings>) =>
  nothingElse<EffectiveSettings>(fields, {
    protocol: { value: "ssh", origin: { kind: "default" } },
    web_links: [],
    forwards: [],
    buttons: [],
    tags: [],
    serial: nothingElse({}, {}),
  });

/** What `onchange` was asked to save, latest last. */
let saved: Settings[] = [];

async function start(
  settings: Settings,
  applied: EffectiveSettings,
  item: Item = { kind: "host", id: "Site/r1.yaml" },
  part: "device" | "connection" = "connection",
) {
  document.body.innerHTML = "";
  saved = [];
  const shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("serial_ports", () => []);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(SettingsPanel, {
    target,
    props: {
      item,
      part,
      settings,
      effective: applied,
      hostIds: [],
      onchange: async (change: (current: Settings) => Settings) => {
        saved.push(change(settings));
      },
    },
  });
  flushSync();
  await settle();
}

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";
const field = (key: string) =>
  document.querySelector<HTMLInputElement>(`[name="setting-${key}"]`)!;

async function type(key: string, value: string) {
  const input = field(key);
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
  await settle();
}

test("a proxy inherited from a folder shows with its origin", async () => {
  await start(
    own({}),
    effective({
      proxy: {
        value: "socks5://proxy.example:1080",
        origin: { kind: "folder", path: "Site" },
      },
    }),
  );
  expect(document.querySelector("[data-setting=proxy]")).not.toBeNull();
  const chip = text("[data-inherited=proxy]");
  expect(chip).toContain("socks5://proxy.example:1080");
  expect(chip).toContain("Inherited from Site");
  // Without one anywhere, it says the connection is direct.
  expect(text("[data-inherited=proxy_login]")).toContain("none");
});

test("a proxy the host sets is checked before it is saved", async () => {
  await start(
    own({ proxy: "http://10.0.0.1:3128" }),
    effective({
      proxy: { value: "http://10.0.0.1:3128", origin: { kind: "host" } },
    }),
  );
  expect(field("proxy").value).toBe("http://10.0.0.1:3128");

  for (const [value, says] of [
    ["socks5://alice:secret@proxy:1080", "Proxy login"],
    ["https://proxy:443", "not supported"],
    ["socks5://proxy", "socks5://host:port"],
  ]) {
    await type("proxy", value);
    expect(text("[data-setting-error=proxy]")).toContain(says);
    expect(text("[data-setting-error=proxy]")).not.toContain("secret@");
  }
  expect(saved).toHaveLength(0);

  await type("proxy", "socks5://[2001:db8::1]:1080");
  expect(document.querySelector("[data-setting-error=proxy]")).toBeNull();
  expect(saved.at(-1)?.proxy).toBe("socks5://[2001:db8::1]:1080");

  await type("proxy", "off");
  expect(saved.at(-1)?.proxy).toBe("off");
});

test("a break sequence is written with its control characters spelled out", async () => {
  const sequence = "\r~b\x1d\\";
  await start(
    own({ break_sequence: sequence }),
    effective({
      break_sequence: { value: sequence, origin: { kind: "host" } },
    }),
  );
  expect(field("break_sequence").value).toBe("\\r~b\\x1d\\\\");
  await type("break_sequence", "\\x1Cb\\r");
  expect(saved.at(-1)?.break_sequence).toBe("\x1cb\r");

  await type("break_sequence", "~".repeat(33));
  expect(text("[data-setting-error=break_sequence]")).toContain("32 bytes");
  expect(saved).toHaveLength(1);
});

test("the proxy login names a secret, offered from the stored ones", async () => {
  profiles.view.secrets = ["corp-proxy", "netbox-token"];
  await start(own({ proxy: "http://10.0.0.1:3128" }), effective({}));
  const list = field("proxy_login").getAttribute("list");
  const offered = [
    ...document.querySelectorAll<HTMLOptionElement>(`datalist#${list} option`),
  ].map((option) => option.value);
  expect(offered).toEqual(["corp-proxy", "netbox-token"]);

  await type("proxy_login", "corp-proxy");
  expect(saved.at(-1)?.proxy_login).toBe("corp-proxy");
});

test("a proxy command the host sets is checked before it is saved, and saved as typed", async () => {
  await start(own({}), effective({}));
  expect(document.querySelector("[data-setting=proxy_command]")).not.toBeNull();
  for (const [value, says] of [
    ["ssh -W %h:%p bastion | tee log", "never runs in a shell"],
    ["nc %h %p; rm -rf ~", "never runs in a shell"],
    ["nc $HOST %p", "never runs in a shell"],
    ["nc `id` %p", "never runs in a shell"],
    ['ssh -W "%h:%p bastion', "not closed"],
    ["bin/relay %h %p", "full path"],
    ["%h-relay %p", "arguments"],
    ["nc %h %x", "%h (the host)"],
  ]) {
    await type("proxy_command", value);
    expect(text("[data-setting-error=proxy_command]")).toContain(says);
  }
  expect(saved.every((settings) => !settings.proxy_command)).toBe(true);

  await type("proxy_command", 'ssh -W %h:%p "jump box"');
  expect(
    document.querySelector("[data-setting-error=proxy_command]"),
  ).toBeNull();
  expect(saved.at(-1)?.proxy_command).toBe('ssh -W %h:%p "jump box"');
  await type("proxy_command", "C:\\Tools\\relay.exe %h %p %r");
  expect(saved.at(-1)?.proxy_command).toBe("C:\\Tools\\relay.exe %h %p %r");
});

test("a proxy command inherited from a folder shows with its origin", async () => {
  await start(
    own({}),
    effective({
      proxy_command: {
        value: "ssh -W %h:%p bastion",
        origin: { kind: "folder", path: "Site" },
      },
    }),
  );
  const chip = text("[data-inherited=proxy_command]");
  expect(chip).toContain("ssh -W %h:%p bastion");
  expect(chip).toContain("Inherited from Site");
});

test("a proxy command put in front of a saved login is said as the core says it", () => {
  expect(
    addressChangeText({
      host: "r1.yaml",
      name: "r1",
      profile: "lab",
      was: { address: "10.0.0.1", port: 22 },
      now: {
        address: "10.0.0.1",
        port: 22,
        via: "command ssh -W %h:%p bastion",
      },
      sendsSecret: true,
      jumpHost: false,
      way: "ssh",
    }),
  ).toBe(
    "r1 was 10.0.0.1 directly and is now 10.0.0.1 through the proxy command ssh -W %h:%p bastion",
  );
});

test("the header shows a proxy, and not one turned off", () => {
  const at = (value: string) =>
    effective({ proxy: { value, origin: { kind: "host" } } });
  expect(proxyOf(at("socks5://proxy:1080"))).toBe("socks5://proxy:1080");
  expect(proxyOf(at("off"))).toBeNull();
  expect(proxyOf(effective({}))).toBeNull();
  expect(proxyOf(null)).toBeNull();
  expect(
    proxyOf(
      effective({
        proxy_command: { value: "nc %h %p", origin: { kind: "host" } },
      }),
    ),
  ).toBe("command nc %h %p");
  expect(proxyProblem("")).toBeNull();
  expect(proxyProblem("HTTP://proxy.example:8080/")).toBeNull();
  expect(proxyProblem("socks5://proxy:0")).toContain("1 to 65535");
});

test("a proxy put in front of a saved login is said as the core says it", () => {
  const change = (
    was: LoginPlace,
    now: LoginPlace,
    way: AddressChange["way"] = "ssh",
  ): AddressChange => ({
    host: "r1.yaml",
    name: way === "proxy" ? "corp-proxy" : "r1",
    profile: "lab",
    was,
    now,
    sendsSecret: true,
    jumpHost: false,
    way,
  });
  const direct = { address: "10.0.0.1", port: 22 };
  const through = { ...direct, via: "socks5://proxy:1080" };
  expect(addressChangeText(change(direct, through))).toBe(
    "r1 was 10.0.0.1 directly and is now 10.0.0.1 through the proxy socks5://proxy:1080",
  );
  expect(
    addressChangeText(change(direct, { address: "10.0.0.2", port: 22 })),
  ).toBe("r1 was 10.0.0.1 and is now 10.0.0.2");
  expect(
    addressChangeText(
      change(
        { address: "socks5://proxy:1080", port: 1080 },
        { address: "socks5://evil:1080", port: 1080 },
        "proxy",
      ),
    ),
  ).toBe(
    "the proxy login corp-proxy went to the proxy socks5://proxy:1080 and would now go to the proxy socks5://evil:1080",
  );
});

// A workspace's retention (#357): a value not approved on this computer is
// asked about under its setting, with what it would delete; allowing it
// approves that value and the question goes.
test("a retention the workspace asks for is asked about until allowed", async () => {
  document.body.innerHTML = "";
  const shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("serial_ports", () => []);
  let approved = false;
  shell.answer("retention_asks", () =>
    approved
      ? []
      : [
          {
            kind: "backupVersions",
            setting: "backup_keep_versions",
            value: 1,
            wouldDelete: 4,
            held: false,
            question:
              "This workspace asks to keep only 1 version of this host's configuration; 4 versions kept on this computer would be deleted now. Nothing is deleted until you allow it here.",
          },
        ],
  );
  shell.answer("retention_approve", () => {
    approved = true;
  });
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(SettingsPanel, {
    target,
    props: {
      item: { kind: "host", id: "Site/r1.yaml" },
      // Inherited, yet shown: the question is not folded away.
      settings: own({}),
      effective: effective({
        backup_keep_versions: {
          value: 1,
          origin: { kind: "folder", path: "Site" },
        },
      }),
      hostIds: [],
      part: "connection",
      onchange: async () => {},
    },
  });
  flushSync();
  await settle();
  flushSync();
  const ask = document.querySelector<HTMLElement>(
    "[data-retention-ask=backup_keep_versions]",
  );
  expect(ask?.dataset.wouldDelete).toBe("4");
  expect(text("[data-retention-ask]")).toContain("keep only 1 version");
  expect(shell.called("retention_asks")[0].args).toEqual({
    workspace: "/ws",
    host: "Site/r1.yaml",
  });

  document
    .querySelector<HTMLButtonElement>(
      "[data-retention-allow=backup_keep_versions]",
    )!
    .click();
  await settle();
  flushSync();
  expect(shell.called("retention_approve")[0].args).toEqual({
    workspace: "/ws",
    host: "Site/r1.yaml",
    kind: "backupVersions",
    value: 1,
  });
  expect(document.querySelector("[data-retention-ask]")).toBeNull();
});

// An approved deleting by age that is held (#357) asks once more, with the
// exact count: the yes deletes those versions, bound to that count.
test("a held deleting by age asks to delete the versions it counted", async () => {
  document.body.innerHTML = "";
  const shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("serial_ports", () => []);
  let deleted = false;
  shell.answer("retention_asks", () =>
    deleted
      ? []
      : [
          {
            kind: "backupDays",
            setting: "backup_keep_days",
            value: 2,
            wouldDelete: 37,
            held: true,
            question:
              "Nothing deleted by age: keeping 2 days would remove 37 versions of 40 at once. Delete them?",
          },
        ],
  );
  shell.answer("retention_delete_held", () => {
    deleted = true;
    return 37;
  });
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(SettingsPanel, {
    target,
    props: {
      item: { kind: "host", id: "Site/r1.yaml" },
      settings: own({ backup_keep_days: 2 }),
      effective: effective({
        backup_keep_days: { value: 2, origin: { kind: "host" } },
      }),
      hostIds: [],
      part: "connection",
      onchange: async () => {},
    },
  });
  flushSync();
  await settle();
  flushSync();
  expect(
    document.querySelector("[data-retention-held][data-would-delete='37']"),
  ).not.toBeNull();
  expect(document.querySelector("[data-retention-allow]")).toBeNull();
  const yes = document.querySelector<HTMLButtonElement>(
    "[data-retention-delete=backup_keep_days]",
  )!;
  expect(yes.textContent?.trim()).toBe("Delete these 37");
  yes.click();
  await settle();
  flushSync();
  expect(shell.called("retention_delete_held")[0].args).toEqual({
    workspace: "/ws",
    host: "Site/r1.yaml",
    days: 2,
    count: 37,
  });
  expect(document.querySelector("[data-retention-ask]")).toBeNull();
});

test("a folder's environment the app cannot read is said to be assumed, and can be set to production (#514)", async () => {
  // `environment: Production` in the file: production applies, from the
  // folder itself, whose own value is empty.
  await start(
    own({}),
    effective({
      environment: {
        value: "production",
        origin: { kind: "folder", path: "Site" },
      },
    }),
    { kind: "folder", path: "Site" },
  );
  const chip = text("[data-inherited=environment]");
  expect(chip).toContain("production");
  expect(chip).toContain("Assumed: the file's value cannot be read");
  expect(chip).not.toContain("Inherited");

  document
    .querySelector<HTMLButtonElement>("[data-override=environment]")!
    .click();
  await settle();
  // Not production already: choosing it is then a change, and is saved.
  expect(field("environment").value).toBe("");
  await type("environment", "production");
  expect(saved.at(-1)?.environment).toBe("production");
});

test("a folder's jump host that cannot be read is said to keep hosts from connecting (#620)", async () => {
  const site = { kind: "folder", path: "Site" } as const;
  await start(
    own({}),
    effective({ unusable_jump_host: site, unusable_proxy: site }),
    { kind: "folder", path: "Site" },
  );
  for (const key of ["jump_host", "proxy", "proxy_command"]) {
    const chip = text(`[data-inherited=${key}]`);
    expect(chip).toContain("cannot be read");
    expect(chip).toContain(
      "Keeps the hosts below from connecting until it is put right",
    );
  }

  document
    .querySelector<HTMLButtonElement>("[data-override=jump_host]")!
    .click();
  await settle();
  await type("jump_host", "gw.yaml");
  expect(saved.at(-1)?.jump_host).toBe("gw.yaml");
});

test("a host below says where the jump host that cannot be read is (#620)", async () => {
  await start(
    own({}),
    effective({ unusable_jump_host: { kind: "folder", path: "Site" } }),
  );
  const chip = text("[data-inherited=jump_host]");
  expect(chip).toContain("cannot be read");
  expect(chip).toContain("Site");
  expect(chip).toContain("no connection until it is put right");
});

test("behind a jump host, a proxy that cannot be read keeps nothing from connecting (#620)", async () => {
  const site = { kind: "folder", path: "Site" } as const;
  await start(
    own({}),
    effective({
      jump_host: { value: "gw.yaml", origin: site },
      unusable_proxy: site,
    }),
  );
  const chip = text("[data-inherited=proxy]");
  expect(chip).toContain("cannot be read");
  expect(chip).toContain("not used behind a jump host");
});

test("a platform tried on no real device says so where it is chosen", async () => {
  await start(
    own({ platform: "nxos" }),
    effective({ platform: { value: "nxos", origin: { kind: "host" } } }),
    undefined,
    "device",
  );
  const listed = (name: string, unverified?: boolean) => ({
    definition: { name },
    source: "builtIn",
    error: null,
    unverified,
  });
  inventory.workspace = {
    ...workspaceView("/ws"),
    platforms: [listed("ios"), listed("nxos", true)],
    platform_names: { nxos: { definition: "nxos", usable: true } },
  } as unknown as typeof inventory.workspace;
  flushSync();

  const offered = (name: string) =>
    document
      .querySelector(`#platforms option[value="${name}"]`)
      ?.getAttribute("label");
  expect(offered("nxos")).toBe("nxos: not verified on a real device");
  expect(offered("ios")).toBeNull();
  const match = document.querySelector('[data-platform-match="nxos"]');
  expect(match?.textContent).toContain("(not verified on a real device)");
});
