// The import of another tool's sessions says whose sessions it is about:
// the tabs of two tools can be open side by side (#646).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import { fakeShell, settle } from "../test/shell";
import { workspaceView } from "../test/workspace";
import { inventory, openSessionImport } from "./inventory.svelte";
import SessionImport from "./SessionImport.svelte";

let shown: ReturnType<typeof mount> | null = null;

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  inventory.workspace = null;
});

test("every step of an import names its tool", async () => {
  const shell = fakeShell();
  const workspace = workspaceView("/ws");
  inventory.workspace = workspace;
  shell.answer("session_import_read", () => 1);
  shell.answer("session_import_preview", () => ({
    hosts: [
      {
        source: "r1",
        name: "r1",
        folder: "",
        host: null,
        outcome: { kind: "create" },
      },
    ],
    skipped: [],
    newFolders: [],
    proposedProfiles: [],
  }));
  shell.answer("session_import_run", () => ({
    workspace,
    result: {
      created: [],
      updated: [],
      skipped: [],
      failed: [],
      createdFolders: [],
      profiles: [],
      reloadError: null,
    },
  }));
  const props = {
    tool: "putty" as const,
    folder: "",
    onclose() {},
  };
  shown = mount(SessionImport, { target: document.body, props });
  flushSync();

  const field = document.querySelector<HTMLInputElement>(
    "[name=session-file]",
  )!;
  field.value = "/tmp/putty.reg";
  field.dispatchEvent(new Event("input", { bubbles: true }));
  field.form!.requestSubmit();
  await settle();
  flushSync();
  document.querySelector<HTMLElement>("[data-session-import=import]")!.click();
  await settle();

  for (const step of ["read", "preview", "run"])
    expect(
      shell.called(`session_import_${step}`).map(({ args }) => args.tool),
    ).toEqual(["putty"]);
});

test("opening one tool's tab leaves the folder chosen for another's", () => {
  openSessionImport("mobaxterm", "Madrid");
  openSessionImport("putty", "Paris");

  expect(inventory.sessionImport).toEqual({
    mobaxterm: "Madrid",
    putty: "Paris",
  });
  inventory.sessionImport = {};
});
