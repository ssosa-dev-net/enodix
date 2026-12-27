// The settings page: its sections, the search over them, and the theme
// cards. What each setting does is checked where it takes effect.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import PreferencesView from "./PreferencesView.svelte";
import { SETTINGS_SECTIONS, preferences } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("preferences_save", (args) => args.preferences);
  component = mount(PreferencesView, { target: document.body });
  await settle();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

const all = (selector: string) => [
  ...document.querySelectorAll<HTMLElement>(selector),
];

function find(words: string) {
  const field = document.querySelector<HTMLInputElement>(
    "[name=settings-search]",
  )!;
  field.value = words;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

const shownSections = () =>
  all("[data-settings-section]:not([hidden])").map(
    (part) => part.dataset.settingsSection,
  );

test("every section has its link, and the organisation's only with a policy", () => {
  const usual = SETTINGS_SECTIONS.map(([id]) => id).filter(
    (id) => id !== "organisation",
  );
  expect(shownSections()).toEqual(usual);
  expect(
    all("[data-settings-link]").map((link) => link.dataset.settingsLink),
  ).toEqual(usual);
});

test("a section's name and a setting's find that setting", () => {
  find("appearance theme");
  expect(shownSections()).toContain("appearance");
  find("color scheme");
  expect(shownSections()).toEqual(["appearance"]);
});

test("the search leaves the settings that have every word", () => {
  find("paste right");
  expect(shownSections()).toEqual(["terminal"]);
  const rows = all("[data-settings-section=terminal] [data-setting]").filter(
    (row) => !row.hidden,
  );
  expect(rows).toHaveLength(1);
  expect(
    rows[0].querySelector("[name=preference-right-click-paste]"),
  ).not.toBeNull();
  expect(
    document.querySelector<HTMLButtonElement>("[data-settings-link=vault]")!
      .disabled,
  ).toBe(true);

  // A section's own name shows all of it.
  find("paste safety");
  expect(shownSections()).toContain("safety");
  expect(
    all("[data-settings-section=safety] [data-setting][hidden]"),
  ).toHaveLength(0);

  find("no such thing");
  expect(shownSections()).toEqual([]);
  expect(document.querySelector("[data-settings-none]")).not.toBeNull();

  find("");
  expect(shownSections().length).toBeGreaterThan(5);
  expect(all("[data-setting][hidden]")).toHaveLength(0);
});

test("a theme's card is chosen like any choice, and is saved", async () => {
  const nord = document.querySelector<HTMLInputElement>(
    "[name=preference-dark-theme][value=nord]",
  )!;
  expect(nord.checked).toBe(false);
  nord.click();
  await settle();
  expect(preferences.current.darkTheme).toBe("nord");
  expect(nord.checked).toBe(true);
});

test("the search finds what stands in a section without rows", () => {
  for (const [words, section] of [
    ["syslog", "logs"],
    ["log folder", "logs"],
    ["keymap", "keys"],
    ["shortcut", "keys"],
    ["interpreter", "python"],
    ["check for", "updates"],
    ["zoom", "appearance"],
    ["color", "appearance"],
    ["security", "safety"],
  ]) {
    find(words);
    expect(shownSections(), words).toContain(section);
  }
});

test("going to a section marks it and takes the focus there", () => {
  Element.prototype.scrollIntoView = () => {};
  document.querySelector<HTMLElement>("[data-settings-link=updates]")!.click();
  flushSync();
  expect(document.activeElement?.id).toBe("settings-updates");
  expect(
    document
      .querySelector("[data-settings-link=updates]")!
      .getAttribute("aria-current"),
  ).toBe("true");
});
