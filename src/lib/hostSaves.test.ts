// What acts on hosts waits for the saves still on their way: on a slow file
// server the next one waits in the window for the one before (#494).

import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { hostSavesDone, queueSave } from "./hostSaves";
import { hostLogin } from "./credentials";
import {
  inventory,
  remove,
  removeHostsOf,
  rename,
  renameTo,
  saveHost,
  setFolderDescription,
  setWorkspace,
} from "./inventory.svelte";
import { planJob, type JobStep } from "./jobs";
import { connectRestored } from "./layout";
import { openSession } from "./session";
import { ChangedOnDisk, connectPlan, type WorkspaceView } from "./workspace";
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
  inventory.dialog = null;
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
  const login = hostLogin(WS, "r1");
  const several = connectPlan(WS, { kind: "hosts", ids: ["r1"] });
  const closed = connectRestored(WS, [1], null);
  await settle();
  // The second save is made on what the first one leaves, so it waits here.
  expect(shell.called("host_save")).toHaveLength(1);

  writes[0]!.resolve(saved(0));
  await settle();
  expect(shell.called("host_save")).toHaveLength(2);
  const acts = [
    "session_open",
    "job_plan",
    "host_login",
    "hosts_connect_plan",
    "layout_connect_restored",
  ];
  for (const act of acts) expect(shell.called(act)).toEqual([]);

  writes[1]!.resolve(saved(1));
  await Promise.all([opened, planned, login, several, closed]);
  expect(shell.called("host_save")[1]!.args.host).toMatchObject({
    address: "10.0.0.2",
    description: "the new one",
  });
  for (const act of acts) expect(shell.called(act)).toHaveLength(1);
});

// A save made on r1.yaml after the rename was sent would bring the old file
// back, or fail; one made before it is written first.
test("a rename waits for the saves of its host, as they wait for it", async () => {
  const renamed = pending<unknown>();
  shell.answer("host_rename", () => renamed.promise);
  void saveHost(WS, "r1", { address: "10.0.0.2" });
  void renameTo(WS, { kind: "host", id: "r1" }, "r2");
  await settle();
  expect(shell.called("host_rename")).toEqual([]);

  writes[0]!.resolve(saved(0));
  await settle();
  expect(shell.called("host_rename")).toHaveLength(1);
  const planned = planJob(WS, { kind: "hosts", ids: ["r2"] }, {
    kind: "commands",
  } as unknown as JobStep);
  await settle();
  expect(shell.called("job_plan")).toEqual([]);

  renamed.resolve({
    workspace: workspaceView("/ws", [{ id: "r2" }], 3),
    result: { moved: "r2", notRewritten: [] },
  });
  await planned;
  expect(shell.called("job_plan")).toHaveLength(1);
});

test("a rename in its dialog is queued with the saves too", async () => {
  shell.answer("host_rename", () => Promise.reject("the disk is full"));
  void saveHost(WS, "r1", { address: "10.0.0.2" });
  rename({ kind: "host", id: "r1" });
  const answered = inventory.dialog!.onconfirm({ name: "r2" });
  await settle();
  expect(shell.called("host_rename")).toEqual([]);
  writes[0]!.resolve(saved(0));
  expect(await answered).toContain("the disk is full");
});

test("the reconnect that comes by itself waits for no save", async () => {
  shell.answer("session_open", () => ({ id: 1, consumer: 1 }));
  shell.answer("session_reconnect", () => ({ consumer: 2, note: null }));
  const session = await connect();
  const size = { cols: 80, rows: 24 } as unknown as Parameters<
    typeof session.reconnect
  >[0];
  void saveHost(WS, "r1", { address: "10.0.0.2" });

  const byHand = session.reconnect(size);
  await settle();
  expect(shell.called("session_reconnect")).toEqual([]);
  await session.reconnect(size, true);
  expect(
    shell.called("session_reconnect").map((call) => call.args.automatic),
  ).toEqual([true]);

  writes[0]!.resolve(saved(0));
  await byHand;
  expect(shell.called("session_reconnect")).toHaveLength(2);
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

test("a folder's description is queued with the saves, and says what is on disk", async () => {
  shell.answer("folder_set_description", () =>
    Promise.reject({
      changedOnDisk: { why: "it changed on disk", now: "from a pull" },
    }),
  );
  void saveHost(WS, "r1", { address: "10.0.0.2" });
  const described = setFolderDescription(WS, "", null, "typed here");
  await settle();
  expect(shell.called("folder_set_description")).toEqual([]);
  writes[0]!.resolve(saved(0));
  expect(await described).toBeInstanceOf(ChangedOnDisk);
  expect(inventory.editError).toBeNull();
});

// The core deletes only what is as the window showed it (#596).
test.each([
  ["host_delete", () => remove({ kind: "host", id: "r1" })],
  ["hosts_delete", () => removeHostsOf(["r1"])],
])(
  "what is deleted right after a change of it is as that left it (%s)",
  async (command, asks) => {
    shell.answer(command, () => ({
      workspace: workspaceView("/ws", [], 9),
      result: { failed: [] },
    }));
    void saveHost(WS, "r1", { address: "10.0.0.2" });
    await settle();
    asks();
    const deleted = inventory.dialog!.onconfirm({});
    await settle();
    expect(shell.called(command)).toEqual([]);

    writes[0]!.resolve(saved(0));
    expect(await deleted).toBeNull();
    const shown = [shell.called(command)[0]!.args.shown].flat();
    expect(shown).toEqual([
      expect.objectContaining({ id: "r1", address: "10.0.0.2" }),
    ]);
  },
);
