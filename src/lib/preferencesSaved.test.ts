// A changed preference shows at once and is saved after, which on a slow disk
// takes a while (#494): what the core does by a preference waits for that.

import { beforeEach, expect, test, vi } from "vitest";
import { configTextForExport, exportConfig, startJob } from "./jobs";
import { planGroupPaste, planPaste, planSessionsPaste } from "./paste";
import { changePreferences, preferencesSaved } from "./preferences.svelte";
import { logTicketNeeded, openSession } from "./session";
import { planSchedule, setSchedule, type NewSchedule } from "./schedules";
import { startSteps, stepsPreview } from "./steps";
import type { PasteSafety } from "./workspace";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
});

const WS = rootAt("/ws");
const TARGET = {
  kind: "host" as const,
  workspace: WS,
  id: "r1.yaml",
  credentials: null,
};

/** What goes by a preference, by the command it sends. */
const ASKS: [string, () => Promise<unknown>][] = [
  ["job_start", () => startJob(1, [], 1, "all hosts", "digest")],
  ["config_export", () => exportConfig(WS, "r1.yaml", "v1", "D:/copies")],
  ["config_text_for_export", () => configTextForExport(WS, "r1.yaml", "v1")],
  ["paste_plan", () => planPaste("show version", {} as PasteSafety, 1)],
  ["paste_plan_group", () => planGroupPaste(1, [])],
  ["paste_plan_sessions", () => planSessionsPaste([])],
  ["steps_preview", () => stepsPreview(WS, 1, "Save", {})],
  ["steps_start", () => startSteps(WS, 1, "Save", {}, "d", true, () => {})],
  ["log_ticket_needed", () => logTicketNeeded(TARGET)],
  [
    "schedule_plan",
    () => planSchedule(WS, { kind: "backup" }, { kind: "all" }, false, false),
  ],
  ["schedule_set", () => setSchedule(WS, {} as NewSchedule)],
  [
    "session_open",
    () =>
      openSession(
        { kind: "target", target: TARGET, name: "r1", title: "r1" },
        1,
        { cols: 80, rows: 24 },
        {} as Parameters<typeof openSession>[3],
      ),
  ],
];

test.each(ASKS)("%s waits for the preferences", async (command, ask) => {
  const saving = pending<unknown>();
  shell.answer("preferences_save", () => saving.promise);
  shell.answer(command, () => new Promise(() => {}));
  const changed = changePreferences({ pasteConfirm: true } as never);
  void ask();
  await settle();
  expect(shell.called("preferences_save")).toHaveLength(1);
  expect(shell.called(command)).toEqual([]);

  // Refused: it goes by the ones before.
  saving.reject("the file cannot be written");
  await changed;
  await settle();
  expect(shell.called(command)).toHaveLength(1);
});

test("closing the app waits for them only so long", async () => {
  vi.useFakeTimers();
  try {
    const slow = pending<unknown>();
    shell.answer("preferences_save", () => slow.promise);
    const changed = changePreferences({});
    let done = false;
    const waited = preferencesSaved(5000).then(() => (done = true));
    await vi.advanceTimersByTimeAsync(4900);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(done).toBe(true);
    await waited;
    slow.reject("too late");
    await changed;
  } finally {
    vi.useRealTimers();
  }
});
