// The Preferences' Secret managers section (#177): the client of each
// manager with its full path or why there is none, and choosing another.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { preferences } from "./preferences.svelte";
import SecretManagersSection from "./SecretManagersSection.svelte";
import type { ManagerProgram } from "./secretManagers";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;

/** What the shell lists for the programs the preferences set. */
function listed(): ManagerProgram[] {
  const set = preferences.current.secretManagerPrograms.one_password ?? null;
  return [
    {
      manager: "one_password",
      title: "1Password",
      program: "op",
      chosen: set !== null,
      path: set ?? "/usr/bin/op",
      problem: null,
    },
    {
      manager: "bitwarden",
      title: "Bitwarden",
      program: "bw",
      chosen: false,
      path: null,
      problem: "its command line client (bw) was not found on the PATH",
    },
  ];
}

beforeEach(async () => {
  preferences.current.secretManagerPrograms = { vault: "/opt/vault" };
  shell = fakeShell();
  shell.answer("secret_managers_list", listed);
  shell.answer("preferences_save", (args) => args.preferences);
  shell.answer("plugin:dialog|open", () => "/opt/op");
  shown = mount(SecretManagersSection, { target: document.body });
  await settle();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  preferences.current.secretManagerPrograms = {};
});

const row = (manager: string) =>
  document.querySelector(`[data-secret-manager="${manager}"]`)!;
const text = (manager: string) =>
  row(manager)
    .querySelector("[data-secret-manager-state]")!
    .textContent!.replace(/\s+/g, " ")
    .trim();

async function click(manager: string, action: string) {
  row(manager)
    .querySelector<HTMLButtonElement>(
      `[data-secret-manager-action="${action}"]`,
    )!
    .click();
  await settle();
  await settle();
}

test("each manager shows the program that runs, or why none does", () => {
  expect(text("one_password")).toBe("/usr/bin/op (from the PATH)");
  expect(text("bitwarden")).toContain("was not found on the PATH");
});

test("another program is chosen, and given up for the one on the PATH", async () => {
  await click("one_password", "browse");
  const saved = () =>
    (
      shell.called("preferences_save").at(-1)!.args.preferences as {
        secretManagerPrograms: Record<string, string>;
      }
    ).secretManagerPrograms;
  expect(saved()).toEqual({ vault: "/opt/vault", one_password: "/opt/op" });
  expect(text("one_password")).toBe("/opt/op (chosen here)");

  await click("one_password", "reset");
  expect(saved()).toEqual({ vault: "/opt/vault" });
  expect(text("one_password")).toBe("/usr/bin/op (from the PATH)");
});
