// The import of another tool's sessions says whose sessions it is about:
// the tabs of two tools can be open side by side (#646).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import { fakeShell, pending, settle } from "../test/shell";
import { workspaceView } from "../test/workspace";
import { inventory, openSessionImport } from "./inventory.svelte";
import { unsavedFormsInTabs } from "./leftBehind.svelte";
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
  // Asked about before a layout, a switch or a quit drops it (#683).
  expect(unsavedFormsInTabs()).toEqual([
    "what you chose for the import from PuTTY or KiTTY",
  ]);
  document.querySelector<HTMLElement>("[data-session-import=import]")!.click();
  flushSync();
  // Being written: a layout waits for it, and nothing is lost.
  expect(unsavedFormsInTabs()).toEqual([]);
  await settle();
  expect(unsavedFormsInTabs()).toEqual([]);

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

test("the preview has the keyboard, and follows a name changed while it is read", async () => {
  const shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("session_import_read", () => 2);
  const proposed = ["ann", "bob"].map((username) => ({
    username,
    suggestedName: username,
    rows: 1,
    problem: null,
    exists: false,
  }));
  const preview = {
    hosts: [],
    skipped: [],
    newFolders: [],
    proposedProfiles: proposed,
  };
  shell.answer("session_import_preview", () => preview);
  const props = { tool: "putty" as const, folder: "", onclose() {} };
  shown = mount(SessionImport, { target: document.body, props });
  flushSync();
  const type = async (selector: string, value: string) => {
    const field = document.querySelector<HTMLInputElement>(selector)!;
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    flushSync();
    return field;
  };
  (await type("[name=session-file]", "/tmp/putty.reg")).form!.requestSubmit();
  await settle();
  flushSync();
  expect(document.activeElement).toBe(
    document.querySelector("[data-preview-summary]"),
  );

  // Two names are changed while the preview for the first one is read, which
  // fails: the core is asked again with both.
  shell.calls.length = 0;
  const first = pending<typeof preview>();
  shell.answer("session_import_preview", () =>
    shell.called("session_import_preview").length === 1
      ? first.promise
      : preview,
  );
  await type("[name=session-profile-0]", "lab");
  await type("[name=session-profile-1]", "core");
  first.reject("no such name");
  await settle();
  flushSync();
  const asked = shell.called("session_import_preview");
  expect(asked).toHaveLength(2);
  expect(JSON.stringify(asked[1].args)).toContain('"name":"lab"');
  expect(JSON.stringify(asked[1].args)).toContain('"name":"core"');
  expect(document.querySelector("[data-session-import-error]")).toBeNull();
});
