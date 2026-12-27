// What the menus on hosts and folders offer (#705): the same list wherever
// they open, and why an entry cannot be used.

import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import { filterEntries, folderEntries, hostEntries } from "./itemMenus";
import type { MenuEntry } from "./Menu.svelte";
import { fakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

beforeEach(() => {
  fakeShell();
  inventory.workspace = workspaceView("/ws");
});

afterEach(() => {
  inventory.workspace = null;
});

const ids = (entries: MenuEntry[]) =>
  entries.map((entry) => ("separator" in entry ? "-" : entry.id));
const r1 = { id: "r1.yaml", name: "r1" };

test("a host's menu in the list and in its details differ only in connecting and the logs", () => {
  const list = ids(hostEntries(r1, null, { connect: () => {} }));
  const sheet = ids(hostEntries(r1, null, { logs: true }));
  expect(list.filter((id) => !id?.startsWith("connect") && id !== "-")).toEqual(
    sheet.filter((id) => id !== "session-logs" && id !== "-"),
  );
  // No line before the first entry, nor two in a row.
  for (const entries of [list, sheet]) {
    expect(entries[0]).not.toBe("-");
    expect(entries.join(" ")).not.toContain("- -");
  }
});

test("the whole workspace is not renamed, moved or deleted, and its menu ends with an entry", () => {
  const root = { path: "", name: "ws" };
  const sheet = ids(folderEntries(root, {}));
  for (const id of ["rename", "move", "delete"])
    expect(sheet).not.toContain(id);
  expect(sheet.at(-1)).not.toBe("-");
});

test("a filter that shows no host says so on its jobs, and can still be deleted", () => {
  const entries = filterEntries("Core", 0, () => {});
  const jobs = entries.filter(
    (entry) => !("separator" in entry) && entry.id !== "delete-filter",
  );
  expect(jobs.length).toBeGreaterThan(0);
  for (const job of jobs)
    expect(job).toMatchObject({
      disabled: true,
      title: "The filter shows no host",
    });
  expect(entries.at(-1)).not.toHaveProperty("disabled");
});
