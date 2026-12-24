// The config git store's row in Preferences (#531): it is about the open
// workspace, and leaves the others' repositories alone. What is committed
// where is the core's (`tests/config_git_store.rs`).

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import PreferencesView from "./PreferencesView.svelte";
import { inventory } from "./inventory.svelte";
import { preferences } from "./preferences.svelte";
import type { WorkspaceView } from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let view: ReturnType<typeof mount>;
const before = { ...preferences.current };

const show = (id: string | null) => {
  inventory.workspace = { id, root: "C:/ws" } as unknown as WorkspaceView;
  return settle();
};
const field = () =>
  document.querySelector<HTMLInputElement>(
    "[name=preference-config-git-repository]",
  )!;
const type = async (folder: string) => {
  field().value = folder;
  field().dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
};

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("preferences_save", (args) => args.preferences);
  // What a version before #531 kept, for every workspace.
  preferences.current = { ...before, configGitRepository: "/srv/configs" };
  await show("acme");
  view = mount(PreferencesView, { target: document.body });
  await settle();
});

afterEach(async () => {
  await unmount(view);
  inventory.workspace = null;
  preferences.current = { ...before };
});

test("each workspace has its own repository, or none", async () => {
  expect(field().value).toBe("/srv/configs");
  await type(" /srv/acme ");
  expect(field().value).toBe("/srv/acme");

  await show("other");
  expect(field().value).toBe("/srv/configs");
  await type("");
  expect(field().value).toBe("");
  expect(preferences.current.configGitRepositories).toEqual({
    acme: "/srv/acme",
    other: "",
  });
  expect(preferences.current.configGitRepository).toBe("/srv/configs");

  await show("acme");
  expect(field().value).toBe("/srv/acme");
});

test("with no workspace to choose one for, the row cannot be changed", async () => {
  await show(null);
  expect(field().disabled).toBe(true);
  expect(field().value).toBe("");
  expect(
    document.querySelector<HTMLButtonElement>("[data-config-git-browse]")!
      .disabled,
  ).toBe(true);
});
