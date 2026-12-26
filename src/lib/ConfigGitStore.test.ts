// The config git store's row in Preferences (#531): it is about the open
// workspace, and leaves the others' repositories alone. What is committed
// where is the core's (`tests/config_git_store.rs`).

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { approvalsChanged } from "./approvals.svelte";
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

const note = () =>
  document.querySelector<HTMLElement>("[data-outer-repository]");

test("a folder inside another repository asks once, and says what follows", async () => {
  let approved = false;
  shell.answer("config_git_outer", ({ folder }) =>
    folder === "/home/me/work/configs"
      ? { folder, repository: "/home/me/work", approved }
      : null,
  );
  await type("/srv/own");
  expect(note()).toBeNull();

  await type("/home/me/work/configs");
  expect(note()?.dataset.outerRepository).toBe("asking");
  expect(note()?.textContent).toContain("/home/me/work");
  expect(note()?.textContent).toContain("pushed");
  expect(shell.called("config_git_outer_approve")).toHaveLength(0);

  // What cannot be kept is said, and the question stays.
  const allow = async () => {
    document
      .querySelector<HTMLButtonElement>("[data-outer-repository-allow]")!
      .click();
    await settle();
  };
  shell.answer("config_git_outer_approve", () => {
    throw "the approval could not be kept";
  });
  await allow();
  expect(
    document.querySelector("[data-outer-repository-error]")?.textContent,
  ).toContain("could not be kept");
  expect(note()?.dataset.outerRepository).toBe("asking");

  shell.answer("config_git_outer_approve", () => {
    approved = true;
  });
  await allow();
  expect(shell.called("config_git_outer_approve")[1].args).toEqual({
    folder: "/home/me/work/configs",
    repository: "/home/me/work",
  });
  expect(note()?.dataset.outerRepository).toBe("approved");
  expect(document.querySelector("[data-outer-repository-error]")).toBeNull();

  // Taken back in the list of approvals: it asks again.
  approved = false;
  approvalsChanged();
  await settle();
  expect(note()?.dataset.outerRepository).toBe("asking");

  await type("/srv/own");
  expect(note()).toBeNull();
});

test("the question says when secrets are not masked", async () => {
  shell.answer("config_git_outer", ({ folder }) => ({
    folder,
    repository: "/srv",
    approved: false,
  }));
  await type("/srv/a");
  expect(note()?.textContent).toContain("Known secrets are masked");
  document
    .querySelector<HTMLInputElement>("[name=preference-config-git-mask]")!
    .click();
  await settle();
  expect(note()?.textContent).toContain("secrets are readable");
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
