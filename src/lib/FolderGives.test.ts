// What a new host takes from its folder, shown where the host is added: what
// its folders say of where the app connects and with which login, and nothing
// that is only the app's default.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import Dialog from "./Dialog.svelte";
import { inventory, newHost, setWorkspace } from "./inventory.svelte";
import { fakeShell, settle } from "../test/shell";
import type { WorkspaceView } from "./workspace";
import { rootAt } from "../test/workspace";

let app: ReturnType<typeof mount> | undefined;
afterEach(async () => {
  if (app) await unmount(app);
  app = undefined;
  inventory.dialog = null;
});

const standard = (value: unknown) => ({ value, origin: { kind: "default" } });
const from = (path: string, value: unknown) => ({
  value,
  origin: { kind: "folder", path },
});

const SETTINGS = {
  protocol: standard("ssh"),
  port: null,
  credential_profile: from("lab", "ops"),
  jump_host: null,
  unusable_jump_host: { kind: "folder", path: "lab" },
  proxy: from("", "socks5://10.0.0.9:1080"),
  proxy_login: null,
  proxy_command: null,
  unusable_proxy: null,
  legacy_crypto: from("lab", true),
  telnet_tls: standard(false),
  tls_ca_file: null,
  agent_forwarding: standard(false),
  x11_forwarding: standard("off"),
  answer_login: standard(false),
  enter_enable: standard(false),
  backup_on_login: standard(false),
  serial: { port: from("lab", "COM3") },
  forwards: [from("lab", { name: "web", forward: "L 8080:\u202Edb:80" })],
};

async function shownFor(answer: () => unknown) {
  const shell = fakeShell();
  shell.answer("settings_resolve", answer);
  setWorkspace({
    revision: 1,
    root: rootAt("/w"),
    tree: { name: "w", path: "", folders: [], hosts: [], settings: {} },
  } as unknown as WorkspaceView);
  newHost("lab");
  app = mount(Dialog, {
    target: document.body,
    props: { request: inventory.dialog!, onclose: () => {} },
  });
  flushSync();
  await settle();
  expect(shell.called("settings_resolve")[0].args.item).toEqual({
    kind: "folder",
    path: "lab",
  });
  return document.querySelector("[data-folder-gives]");
}

test("the new host's dialog says what the host takes from its folder", async () => {
  const gives = await shownFor(() => SETTINGS);
  const lines = [...gives!.querySelectorAll("li")].map((line) =>
    line.textContent!.replace(/\s+/g, " ").trim(),
  );
  expect(lines).toEqual([
    "Serial port: COM3 from lab",
    "Credential profile: ops from lab",
    "Jump host: cannot be read, so nothing connects from lab",
    "Proxy: socks5://10.0.0.9:1080 from workspace",
    "Legacy crypto: on from lab",
    "Port forward: web: L 8080:\\u{202E}db:80 from lab",
  ]);
});

test("a folder that gives nothing shows nothing, one that cannot be read says so", async () => {
  const nothing = {
    ...SETTINGS,
    credential_profile: null,
    unusable_jump_host: null,
    proxy: null,
    legacy_crypto: standard(false),
    serial: { port: null },
    forwards: [],
  };
  expect(await shownFor(() => nothing)).toBeNull();
  await unmount(app!);
  app = undefined;
  const failed = await shownFor(() => Promise.reject("lab is gone"));
  expect(failed!.textContent).toContain("lab is gone");
});
