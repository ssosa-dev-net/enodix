// The Logins view shows the profiles as they are, not as they were
// when the list was last fetched (#121): a session can save a key's
// passphrase in its profile, and the view, opened or open, follows.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import CredentialsView from "./CredentialsView.svelte";
import type { AgentRequest, ProfilesView } from "./credentials";
import { inventory } from "./inventory.svelte";
import { profiles } from "./profiles.svelte";
import type { WorkspaceView } from "./workspace";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";

const listed = (hasPassphrase: boolean): ProfilesView => ({
  profiles: [
    {
      name: "key-asks",
      username: "eng",
      auth: {
        kind: "private_key",
        key_file: "C:\\keys\\id_ed25519",
        has_passphrase: hasPassphrase,
      },
      has_enable_secret: false,
    },
  ],
  missing: [],
  secrets: [],
  proxy_logins: [],
  needs_vault: false,
  no_keychain: null,
});

let shell: FakeShell;
let stored: boolean;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  stored = false;
  shell.answer("profiles_list", () => listed(stored));
  shell.answer("credential_agent_decisions", () => []);
  shell.answer("credential_agent_requests", () => []);
  inventory.workspace = {
    root: "/ws",
    tree: { name: "lab" },
  } as unknown as WorkspaceView;
  // What the window fetched before: the profile without its passphrase.
  profiles.view = listed(false);
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  inventory.workspace = null;
});

async function editForm() {
  target
    .querySelector<HTMLButtonElement>(
      '[data-profile="key-asks"] [data-profile-edit]',
    )!
    .click();
  await settle();
  return target.querySelector<HTMLInputElement>("[name=profile-passphrase]")!;
}

// First: the view listens once per window, with the first test's shell.
test("an open view follows a profile the core changed on its own", async () => {
  shown = mount(CredentialsView, { target });
  await settle();
  expect(profiles.view.profiles[0].auth).toMatchObject({
    has_passphrase: false,
  });

  stored = true;
  await shell.emit("profiles-changed", null);
  await settle();

  expect(profiles.view.profiles[0].auth).toMatchObject({
    has_passphrase: true,
  });
});

test("opened after a session saved the passphrase, the view shows it stored", async () => {
  stored = true;
  shown = mount(CredentialsView, { target });
  await settle();

  expect((await editForm()).placeholder).toBe("Unchanged");
});

// On Linux without a Secret Service (#97) the view says why there is no
// keychain; with one it says nothing about it.
test("without a keychain, the view says why", async () => {
  const reason =
    "no Secret Service (GNOME Keyring, KWallet) answers in this session";
  shell.answer("profiles_list", () => ({
    ...listed(false),
    no_keychain: reason,
  }));
  shown = mount(CredentialsView, { target });
  await settle();

  const note = target.querySelector("[data-profiles-no-keychain]");
  expect(note?.textContent).toContain(reason);
  expect(note?.textContent).toContain("only in the vault");
});

test("with a keychain, nothing is said about one missing", async () => {
  shown = mount(CredentialsView, { target });
  await settle();

  expect(target.querySelector("[data-profiles-no-keychain]")).toBeNull();
});

// A secret is sent to a proxy only once marked as a proxy login (#344):
// the view says which are, and the user marks or unmarks one in place.
test("a secret is marked as a proxy login in the list, and unmarked", async () => {
  let marked = ["corp-proxy"];
  const withSecrets = (): ProfilesView => ({
    ...listed(false),
    secrets: ["corp-proxy", "netbox"],
    proxy_logins: marked,
  });
  shell.answer("profiles_list", withSecrets);
  shell.answer("secret_proxy_login", (args) => {
    const name = String(args.name);
    marked = args.proxyLogin
      ? [...marked, name]
      : marked.filter((each) => each !== name);
    return withSecrets();
  });
  shown = mount(CredentialsView, { target });
  await settle();

  const row = (name: string) =>
    target.querySelector<HTMLElement>(`[data-secret="${name}"]`)!;
  const toggle = (name: string) =>
    row(name).querySelector<HTMLInputElement>("[data-secret-proxy-toggle]")!;
  expect(row("corp-proxy").dataset.secretProxyLogin).toBe("true");
  expect(row("corp-proxy").textContent).toContain("Proxy login");
  expect(row("netbox").dataset.secretProxyLogin).toBe("false");
  expect(toggle("netbox").checked).toBe(false);

  toggle("corp-proxy").click();
  await settle();
  expect(shell.called("secret_proxy_login").at(-1)?.args).toEqual({
    workspace: "/ws",
    name: "corp-proxy",
    proxyLogin: false,
  });
  expect(row("corp-proxy").dataset.secretProxyLogin).toBe("false");
  expect(toggle("corp-proxy").checked).toBe(false);
});

test("what scripts did on open sessions never hides a login or a stolen token", async () => {
  const request = (changes: Partial<AgentRequest>): AgentRequest => ({
    atMs: 0,
    kind: "session",
    scope: "ws",
    name: "Site/r1.yaml",
    program: "enodix-cli.exe",
    process: 1,
    job: "scripts/drive.py",
    outside: false,
    refused: null,
    found: true,
    count: 1,
    uses: [],
    ...changes,
  });
  const refused = (changes: Partial<AgentRequest>) =>
    request({ found: false, refused: "you said no", ...changes });
  // Newest first: a script's many sessions, then what matters more.
  shell.answer("credential_agent_requests", () => [
    ...Array.from({ length: 60 }, (_, index) =>
      request({ name: `Site/h${index}.yaml`, uses: ["read"] }),
    ),
    ...Array.from({ length: 60 }, (_, index) =>
      refused({ name: `Site/h${index}.yaml` }),
    ),
    refused({ name: "Site/stolen.yaml", outside: true }),
    request({ kind: "profile", name: "lab" }),
  ]);
  shown = mount(CredentialsView, { target });
  await settle();
  const names = (list: string) =>
    [
      ...target.querySelectorAll<HTMLElement>(
        `[data-agent-requests="${list}"] [data-agent-request]`,
      ),
    ].map((item) => item.dataset.agentRequest);
  expect(names("given")).toEqual(["lab"]);
  expect(names("nothing")).toEqual(["Site/stolen.yaml"]);
  expect(names("sessions")).toHaveLength(20);
  expect(names("sessions-refused")).toHaveLength(20);
  expect(
    target
      .querySelector('[data-agent-requests="sessions"] li')
      ?.textContent?.replace(/\s+/g, " "),
  ).toContain("job scripts/drive.py, let in, it read there");
});

/** The view with one secret, `token`. */
async function withSecret() {
  const view = { ...listed(false), secrets: ["token"] };
  shell.answer("profiles_list", () => view);
  shown = mount(CredentialsView, { target });
  await settle();
  return view;
}
const press = async (selector: string) => {
  target.querySelector<HTMLElement>(selector)!.click();
  await settle();
};

test("a secret saved after its form was left does not close the next form", async () => {
  const view = await withSecret();
  const save = pending<ProfilesView>();
  shell.answer("secret_save", () => save.promise);
  const type = (name: string, value: string) => {
    const input = target.querySelector<HTMLInputElement>(`[name=${name}]`)!;
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  await press("[aria-label='New secret']");
  type("secret-name", "one");
  type("secret-value", "x");
  target.querySelector<HTMLFormElement>("[data-secret-form]")!.requestSubmit();
  await settle();
  await press("[data-secret-action=cancel]");
  await press("[aria-label='New secret']");
  type("secret-name", "two");
  save.resolve(view);
  await settle();
  expect(
    target.querySelector<HTMLInputElement>("[name=secret-name]")?.value,
  ).toBe("two");
});

test("a proxy mark that is not saved goes back", async () => {
  await withSecret();
  shell.answer("secret_proxy_login", () => {
    throw "the keychain is locked";
  });
  await press("[data-secret-proxy-toggle]");
  expect(target.textContent).toContain("the keychain is locked");
  expect(
    target.querySelector<HTMLInputElement>("[data-secret-proxy-toggle]")!
      .checked,
  ).toBe(false);
});
