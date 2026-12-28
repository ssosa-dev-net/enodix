// Config history (#163): searching every host's latest configuration, and
// comparing this host's latest version with another host's.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ConfigHistory from "./ConfigHistory.svelte";
import ConfigSearchPanel from "./ConfigSearchPanel.svelte";
import type { ConfigSearchResults } from "./jobs";
import { inventory } from "./inventory.svelte";
import { liveJobs } from "./jobs.svelte";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
import { workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
});

afterEach(() => {
  inventory.workspace = null;
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function type(name: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(`[name=${name}]`)!;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function check(name: string) {
  document.querySelector<HTMLInputElement>(`[name=${name}]`)!.click();
}

const found = (
  over: Partial<ConfigSearchResults> = {},
): ConfigSearchResults => ({
  matches: [
    {
      host: "Site/r1.yaml",
      version: "2026-05-01_10-00-00Z",
      line: 2,
      text: "ip access-list extended EDGE‮IN",
      before: ["hostname r1"],
      after: [" permit ip any any"],
    },
  ],
  capped: false,
  hostsSearched: 3,
  unreadable: [],
  ...over,
});

test("a search asks for literal, case-insensitive text by default and shows each hit", async () => {
  shell.answer("config_search", () => found());
  component = mount(ConfigSearchPanel, { target: document.body });

  type("config-search-query", "edge");
  flushSync();
  document
    .querySelector<HTMLButtonElement>("[data-config-action=search]")!
    .click();
  await settle();

  expect(shell.called("config_search")[0].args).toEqual({
    workspace: "/ws",
    search: { query: "edge", regex: false, caseSensitive: false, context: 2 },
  });
  const hit = document.querySelector("[data-config-match]")!;
  expect(hit.getAttribute("data-host")).toBe("Site/r1.yaml");
  expect(hit.getAttribute("data-line")).toBe("2");
  // The bidi override is written out, not applied.
  expect(hit.querySelector("[data-config-match-text]")!.textContent).toBe(
    "ip access-list extended EDGE\\u{202E}IN",
  );
  expect(hit.textContent).toContain("hostname r1");
  expect(hit.textContent).toContain("permit ip any any");
  expect(
    document
      .querySelector("[data-config-search-summary]")!
      .getAttribute("data-capped"),
  ).toBe("false");
});

test("the regex and match-case options are sent, and a cap is said", async () => {
  shell.answer("config_search", () => found({ capped: true }));
  component = mount(ConfigSearchPanel, { target: document.body });

  type("config-search-query", "^ deny");
  check("config-search-regex");
  check("config-search-case");
  flushSync();
  document
    .querySelector<HTMLButtonElement>("[data-config-action=search]")!
    .click();
  await settle();

  expect(shell.called("config_search")[0].args).toEqual({
    workspace: "/ws",
    search: { query: "^ deny", regex: true, caseSensitive: true, context: 2 },
  });
  const summary = document.querySelector("[data-config-search-summary]")!;
  expect(summary.getAttribute("data-capped")).toBe("true");
  expect(summary.textContent).toContain("Only the first 1 are shown");
});

test("a bad pattern is shown as an error and no results", async () => {
  shell.answer("config_search", () => {
    throw "the search cannot be used: unclosed group";
  });
  component = mount(ConfigSearchPanel, { target: document.body });
  type("config-search-query", "(");
  flushSync();
  document
    .querySelector<HTMLButtonElement>("[data-config-action=search]")!
    .click();
  await settle();
  expect(
    document.querySelector("[data-config-search-error]")!.textContent,
  ).toContain("unclosed group");
  expect(document.querySelector("[data-config-match]")).toBeNull();
});

test("a host's latest version is compared with another host's", async () => {
  shell.answer("config_versions", () => [
    { id: "2026-05-01_10-00-00Z", lines: 2, bytes: 20 },
  ]);
  shell.answer("config_version", () => "hostname r1\n");
  shell.answer("config_backed_up", () => [
    {
      host: "r1.yaml",
      versions: 1,
      newest: "2026-05-01_10-00-00Z",
      lastBackup: "2026-05-01_10-00-00Z",
      last: "first",
    },
    {
      host: "r2.yaml",
      versions: 1,
      newest: "2026-05-02_10-00-00Z",
      lastBackup: "2026-05-02_10-00-00Z",
      last: "first",
    },
  ]);
  shell.answer("config_compare_hosts", () => ({
    oldVersion: "2026-05-01_10-00-00Z",
    newVersion: "2026-05-02_10-00-00Z",
    lines: [
      { kind: "removed", old: 1, text: "hostname r1" },
      { kind: "added", new: 1, text: "hostname r2" },
    ],
  }));
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();

  // Only the other host is offered.
  const options = [
    ...document.querySelectorAll<HTMLOptionElement>(
      "[name=config-other-host] option",
    ),
  ];
  expect(options.map((o) => o.value)).toEqual(["r2.yaml"]);
  document
    .querySelector<HTMLButtonElement>("[data-config-action=compare-host]")!
    .click();
  await settle();

  expect(shell.called("config_compare_hosts")[0].args).toEqual({
    workspace: "/ws",
    first: "r1.yaml",
    second: "r2.yaml",
  });
  expect(
    document.querySelector("[data-diff]")!.getAttribute("data-diff-changes"),
  ).toBe("2");
  expect(document.querySelector("[data-diff-caption]")!.textContent).toContain(
    "r2.yaml",
  );
});

test("a plain compare after comparing hosts shows no host caption", async () => {
  shell.answer("config_versions", () => [
    { id: "2026-05-02_10-00-00Z", lines: 2, bytes: 20 },
    { id: "2026-05-01_10-00-00Z", lines: 2, bytes: 20 },
  ]);
  shell.answer("config_version", () => "hostname r1\n");
  shell.answer("config_backed_up", () => [
    {
      host: "r2.yaml",
      versions: 1,
      newest: "2026-05-02_10-00-00Z",
      lastBackup: "2026-05-02_10-00-00Z",
      last: "first",
    },
  ]);
  shell.answer("config_compare_hosts", () => ({
    oldVersion: "2026-05-02_10-00-00Z",
    newVersion: "2026-05-02_10-00-00Z",
    lines: [{ kind: "added", new: 1, text: "hostname r2" }],
  }));
  shell.answer("config_diff", () => [
    { kind: "added", new: 1, text: "hostname r1" },
  ]);
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  const click = (action: string) =>
    document
      .querySelector<HTMLButtonElement>(`[data-config-action=${action}]`)!
      .click();
  click("compare-host");
  await settle();
  expect(document.querySelector("[data-diff-caption]")).not.toBeNull();
  click("show-changes");
  await settle();
  expect(document.querySelector("[data-diff]")).not.toBeNull();
  expect(document.querySelector("[data-diff-caption]")).toBeNull();
});

test("the history opens on what the newest version changed", async () => {
  shell.answer("config_versions", () => [
    { id: "2026-05-02_10-00-00Z", lines: 2 },
    { id: "2026-05-01_10-00-00Z", lines: 1 },
  ]);
  shell.answer("config_version", () => "hostname r1");
  shell.answer("config_backed_up", () => []);
  shell.answer("config_diff", () => [
    { kind: "same", old: 1, new: 1, text: "hostname r1" },
    { kind: "added", new: 2, text: "ntp server 192.0.2.1" },
  ]);
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  const diff = () => document.querySelector("[data-diff]");
  const text = () => document.querySelector<HTMLElement>("[data-config-text]")!;
  expect(diff()?.getAttribute("data-diff-changes")).toBe("1");
  expect(text().hidden).toBe(true);

  document
    .querySelector<HTMLButtonElement>("[data-config-action=show-text]")!
    .click();
  await settle();
  expect(text().hidden).toBe(false);
  expect(text().textContent).toBe("hostname r1");

  // The oldest version has nothing before it.
  document
    .querySelector<HTMLButtonElement>("[data-config-action=show-changes]")!
    .click();
  document
    .querySelector<HTMLButtonElement>(
      '[data-config-version="2026-05-01_10-00-00Z"]',
    )!
    .click();
  await settle();
  expect(diff()).toBeNull();
  expect(document.querySelector("[data-config-first]")).not.toBeNull();
});

test("the search opens from the history and needs a click", async () => {
  shell.answer("config_versions", () => []);
  shell.answer("config_backed_up", () => []);
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  expect(document.querySelector("[data-config-search]")).toBeNull();
  document
    .querySelector<HTMLButtonElement>("[data-config-action=search-toggle]")!
    .click();
  flushSync();
  expect(document.querySelector("[data-config-search]")).not.toBeNull();
});

test("copying a version asks the core for its text to leave the app", async () => {
  shell.answer("config_versions", () => [
    { id: "2026-05-01_10-00-00Z", lines: 2, bytes: 20 },
  ]);
  shell.answer("config_version", () => "enable secret 5 $1$abc\n");
  shell.answer("config_text_for_export", () => "enable secret 5 <masked>\n");
  shell.answer("config_backed_up", () => []);
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  await settle();
  flushSync();
  document
    .querySelector<HTMLButtonElement>("[data-config-action=copy]")!
    .click();
  await settle();
  expect(shell.called("config_text_for_export")[0].args).toEqual({
    workspace: "/ws",
    host: "r1.yaml",
    version: "2026-05-01_10-00-00Z",
  });
});

test("an older list of versions that answers last is dropped", async () => {
  const answers: Pending<unknown>[] = [];
  shell.answer("config_versions", () => {
    answers.push(pending());
    return answers[answers.length - 1].promise;
  });
  shell.answer("config_version", () => "hostname r1");
  shell.answer("config_backed_up", () => []);
  shell.answer("config_diff", () => []);
  component = mount(ConfigHistory, {
    target: document.body,
    props: { host: "r1.yaml" },
  });
  await settle();
  liveJobs.configs += 1;
  await settle();
  const older = { id: "2026-05-01_10-00-00Z", lines: 1 };
  const newest = { id: "2026-05-02_10-00-00Z", lines: 2 };
  answers[1].resolve([newest, older]);
  await settle();
  answers[0].resolve([older]);
  await settle();
  expect(document.querySelectorAll("[name=config-new] option")).toHaveLength(2);
});
