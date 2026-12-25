// What acts on hosts waits for the saves still on their way: on a slow file
// server the next one waits in the window for the one before (#494).

import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { hostSavesDone, queueSave } from "./hostSaves";
import { inventory, saveHost, setWorkspace } from "./inventory.svelte";
import { planJob, type JobStep } from "./jobs";
import { openSession } from "./session";
import type { WorkspaceView } from "./workspace";
import {
  fakeShell,
  pending,
  settle,
  type FakeShell,
  type Pending,
} from "../test/shell";
import { rootAt, workspaceView } from "../test/workspace";

const WS = rootAt("/ws");

let shell: FakeShell;
/** The saves the shell has been sent, each written when the test says so. */
let writes: Pending<unknown>[];

/** The workspace with r1 as the save `call` leaves it. */
function saved(call: number): { workspace: WorkspaceView; result: null } {
  const host = shell.called("host_save")[call]!.args.host as { id: string };
  return { workspace: workspaceView("/ws", [host], call + 2), result: null };
}

beforeEach(() => {
  shell = fakeShell();
  writes = [];
  shell.answer("host_save", () => {
    const write = pending<unknown>();
    writes.push(write);
    return write.promise;
  });
  setWorkspace(workspaceView("/ws", [{ id: "r1", address: "10.0.0.1" }]));
});

afterEach(() => {
  setWorkspace(null);
  inventory.editError = null;
});

const connect = () =>
  openSession(
    {
      kind: "target",
      target: { kind: "host", workspace: WS, id: "r1" },
      name: "r1",
      title: "r1",
    } as unknown as Parameters<typeof openSession>[0],
    1 as unknown as Parameters<typeof openSession>[1],
    { cols: 80, rows: 24 } as unknown as Parameters<typeof openSession>[2],
    {} as unknown as Parameters<typeof openSession>[3],
  );

test("connecting and planning a job wait for every save made before", async () => {
  shell.answer("session_open", () => {
    throw new Error("not in this test");
  });
  void saveHost(WS, "r1", { address: "10.0.0.2" });
  void saveHost(WS, "r1", { description: "the new one" });
  const opened = connect().catch(() => {});
  const planned = planJob(WS, { kind: "hosts", ids: ["r1"] }, {
    kind: "commands",
  } as unknown as JobStep);
  await settle();
  // The second save is made on what the first one leaves, so it waits here.
  expect(shell.called("host_save")).toHaveLength(1);

  writes[0]!.resolve(saved(0));
  await settle();
  expect(shell.called("host_save")).toHaveLength(2);
  expect(shell.called("session_open")).toEqual([]);
  expect(shell.called("job_plan")).toEqual([]);

  writes[1]!.resolve(saved(1));
  await Promise.all([opened, planned]);
  expect(shell.called("host_save")[1]!.args.host).toMatchObject({
    address: "10.0.0.2",
    description: "the new one",
  });
  expect(shell.called("session_open")).toHaveLength(1);
  expect(shell.called("job_plan")).toHaveLength(1);
});

test("a save that fails holds nothing up", async () => {
  const failed = saveHost(WS, "r1", { address: "10.0.0.2" });
  const planned = planJob(WS, { kind: "hosts", ids: ["r1"] }, {
    kind: "commands",
  } as unknown as JobStep);
  await settle();
  writes[0]!.reject("the file cannot be written");
  await Promise.all([failed, planned]);

  expect(inventory.editError).toContain("the file cannot be written");
  expect(shell.called("job_plan")).toHaveLength(1);
});

test("one that throws is told to who queued it, and to nobody else", async () => {
  const thrown = queueSave(() => Promise.reject(new Error("a fault")));
  const next = queueSave(() => Promise.resolve("done"));

  await expect(thrown).rejects.toThrow("a fault");
  await expect(next).resolves.toBe("done");
  await hostSavesDone();
});

test("closing the app waits for them only so long", async () => {
  vi.useFakeTimers();
  try {
    const slow = pending<void>();
    void queueSave(() => slow.promise);
    let done = false;
    const waited = hostSavesDone(5000).then(() => (done = true));
    await vi.advanceTimersByTimeAsync(4900);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(done).toBe(true);
    await waited;
    slow.resolve();
    await hostSavesDone();
  } finally {
    vi.useRealTimers();
  }
});
