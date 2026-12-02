// The Credentials view shows the profiles as they are, not as they were
// when the list was last fetched (#121): a session can save a key's
// passphrase in its profile, and the view, opened or open, follows.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import CredentialsView from "./CredentialsView.svelte";
import type { ProfilesView } from "./credentials";
import { inventory } from "./inventory.svelte";
import { profiles } from "./profiles.svelte";
import type { WorkspaceView } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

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
  needs_vault: false,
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
  inventory.workspace = { tree: { name: "lab" } } as unknown as WorkspaceView;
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
