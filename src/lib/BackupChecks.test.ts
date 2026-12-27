// What a finished backup says of the configuration checks (#710), and that
// everything that shows them asks once.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import BackupChecks from "./BackupChecks.svelte";
import BackupsView from "./BackupsView.svelte";
import type { HostResult } from "./checks";
import { inventory } from "./inventory.svelte";
import { liveJobs } from "./jobs.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let shell: FakeShell;
let mounted: ReturnType<typeof mount>[] = [];
let results: HostResult[];
let revision = 1;

const failed = (host: string, isNew: boolean): HostResult => ({
  host,
  outcome: "failed",
  reason: null,
  findings: [],
  more: 0,
  new: isNew,
});

beforeEach(() => {
  shell = fakeShell();
  results = [failed("r1.yaml", true), failed("r2.yaml", false)];
  shell.answer("checks_run", () => ({
    rules: [{ rule: "Clock", why: "", problem: null, results }],
    backups: [],
  }));
  shell.answer("config_backed_up", () => []);
  inventory.workspace = workspaceView(
    "/w",
    [
      { id: "r1.yaml", name: "r1" },
      { id: "r2.yaml", name: "r2" },
    ],
    ++revision,
  );
});

afterEach(() => {
  for (const component of mounted) void unmount(component);
  mounted = [];
  inventory.workspace = null;
});

const text = () =>
  document
    .querySelector("[data-backup-checks]")
    ?.textContent?.replace(/\s+/g, " ") ?? null;

test("a finished backup names the hosts that fail since it", async () => {
  mounted = [
    mount(BackupChecks, {
      target: document.body,
      props: { hosts: ["r1.yaml", "r2.yaml", "r9.yaml"] },
    }),
    mount(BackupsView, { target: document.body }),
  ];
  await settle();
  expect(text()).toContain("1 host fails since this backup");
  expect(text()).toContain("r1 (Clock)");
  expect(text()).toContain("2 hosts of this backup fail a rule");
  expect(
    document.querySelector("[data-backups-fail]")?.textContent?.trim(),
  ).toBe("2 hosts fail");
  expect(shell.called("checks_run")).toHaveLength(1);

  // The next backup: asked for again.
  results = [failed("r2.yaml", false)];
  liveJobs.configs += 1;
  await settle();
  expect(shell.called("checks_run")).toHaveLength(2);
  expect(text()).not.toContain("since this backup");
  expect(text()).toContain("1 host of this backup fails a rule");
});

test("hosts that are not in the backup are left out, and no rule says nothing", async () => {
  mounted = [
    mount(BackupChecks, {
      target: document.body,
      props: { hosts: ["r3.yaml"] },
    }),
  ];
  await settle();
  expect(text()).toContain("none of these hosts fails a rule");
  shell.answer("checks_run", () => ({ rules: [], backups: [] }));
  liveJobs.configs += 1;
  await settle();
  expect(text()).toBeNull();
});
