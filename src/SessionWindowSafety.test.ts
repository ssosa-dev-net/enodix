// A session in a window of its own follows its host's environment (#705): a
// host that becomes production while the window is open is marked there.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import SessionWindow from "./SessionWindow.svelte";
import { setWorkspace } from "./lib/inventory.svelte";
import type { Layout } from "./lib/layout";
import { preferences } from "./lib/preferences.svelte";
import { fakeShell, opened, settle, type FakeShell } from "./test/shell";
import { workspaceView } from "./test/workspace";

Element.prototype.scrollIntoView = () => {};

let shell: FakeShell;
const DEFAULTS = { ...preferences.current };
let shown: ReturnType<typeof mount> | null = null;

const LAYOUT = {
  root: { kind: "pane", id: 1, tabs: [2], active: 2 },
  activePane: 1,
  group: [],
  groupSize: 0,
  groupRevision: 0,
  kinds: { "2": { kind: "session" } },
  labels: {},
  revision: 1,
} as unknown as Layout;

function workspace(environment: "production" | "lab", revision: number) {
  const view = workspaceView("/ws", [{ id: "r1.yaml", name: "r1" }]);
  view.revision = revision;
  view.host_safety = {
    "r1.yaml": {
      environment,
      lineDelayMs: 0,
      waitPromptSecs: 0,
      encoding: "utf-8",
    },
  };
  return view;
}

async function settled() {
  for (let turn = 0; turn < 4; turn += 1) {
    await settle();
    flushSync();
  }
}

beforeEach(async () => {
  shell = fakeShell("session-1");
  shell.answer("app_name", () => "enodix");
  shell.answer("preferences_get", () => ({ ...DEFAULTS }));
  shell.answer("session_windows_list", () => []);
  shell.answer("session_buttons", () => []);
  shell.answer("workspace_current", () => workspace("lab", 1));
  shell.answer("session_attach", () => ({
    consumer: 1,
    offset: 0,
    encrypted: true,
    agentForwarded: false,
    transport: "ssh",
    state: { state: "connected" },
    algorithms: null,
    logFailure: null,
    backup: null,
    loginAnswered: null,
    sharedJumps: [],
  }));
  shell.answer("session_window_take", () => ({
    sessions: [
      {
        session: 102,
        tab: 2,
        snapshot: "",
        record: {
          ...opened(1).record,
          name: "r1",
          host: "r1.yaml",
          workspace: "/ws",
        },
      },
    ],
    closed: null,
    layout: LAYOUT,
  }));
  shown = mount(SessionWindow, { target: document.body });
  await settled();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  setWorkspace(null);
});

test("a host that becomes production is marked in the window it is open in", async () => {
  const environment = () =>
    document.querySelector<HTMLElement>("[data-tab='2']")?.dataset.environment;
  expect(environment()).toBe("lab");
  expect(document.querySelector("[data-production-frame]")).toBeNull();

  await shell.emit("workspace-changed", workspace("production", 2));
  await settled();

  expect(environment()).toBe("production");
  expect(document.querySelector("[data-production-frame]")).not.toBeNull();
});
