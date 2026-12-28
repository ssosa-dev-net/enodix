// The Backups side view (#70): its list is the newest one asked for.

import { mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import BackupsView from "./BackupsView.svelte";
import type { BackedUpHost } from "./jobs";
import { liveJobs } from "./jobs.svelte";
import { inventory } from "./inventory.svelte";
import { fakeShell, pending, settle, type Pending } from "../test/shell";
import { workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount>;

afterEach(() => {
  void unmount(component);
  inventory.workspace = null;
});

const kept = (...hosts: string[]) =>
  hosts.map((host) => ({
    host,
    versions: 1,
    newest: "2026-05-01_10-00-00Z",
    lastBackup: "2026-05-01_10-00-00Z",
    last: "first",
  })) as BackedUpHost[];

test("an older list that answers last is dropped, and one after the workspace closed", async () => {
  const answers: Pending<BackedUpHost[]>[] = [];
  fakeShell().answer("config_backed_up", () => {
    answers.push(pending<BackedUpHost[]>());
    return answers[answers.length - 1].promise;
  });
  inventory.workspace = workspaceView("/ws", [
    { id: "r1.yaml", name: "r1" },
    { id: "r2.yaml", name: "r2" },
  ]);
  component = mount(BackupsView, { target: document.body });
  await settle();
  liveJobs.configs += 1;
  await settle();
  const listed = () => document.querySelectorAll("[data-backup-host]").length;
  const own = answers.slice(-2);
  own[1].resolve(kept("r1.yaml", "r2.yaml"));
  await settle();
  expect(listed()).toBe(2);
  own[0].resolve(kept("r1.yaml"));
  await settle();
  expect(listed()).toBe(2);

  liveJobs.configs += 1;
  await settle();
  inventory.workspace = null;
  await settle();
  answers[answers.length - 1].resolve(kept("r1.yaml"));
  await settle();
  expect(listed()).toBe(0);
});
