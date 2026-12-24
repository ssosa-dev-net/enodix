// Editing a text file on the device (#167, part 3): Edit in the listing
// opens it, Save writes it back through the shell, and the questions
// (changed on the device, direct write, discarding) each have Cancel
// focused. The core's own checks are in its integration tests.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import FilesTab from "./FilesTab.svelte";
import FileEditor from "./FileEditor.svelte";
import { profiles } from "./profiles.svelte";
import { unsavedEdit } from "./fileTransfers.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import type { BrowserEvent, EditOpened, SaveOutcome } from "./files";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let events: Channel<BrowserEvent>[];

const OPENED: EditOpened = {
  path: "/flash/running.cfg",
  name: "running.cfg",
  text: "hostname r1\nend\n",
  format: { encoding: "utf8", lineEnding: "crLf", mixed: false },
  version: { size: 18, modified: 100, sha256: "aa" },
  notice: null,
};

const SAVED: SaveOutcome = {
  kind: "saved",
  version: { size: 30, modified: 200, sha256: "bb" },
  note: null,
};

beforeEach(() => {
  shell = fakeShell();
  events = [];
  shell.answer("files_open", (args) => {
    events.push(args.onEvent as Channel<BrowserEvent>);
    return events.length;
  });
  shell.answer("host_login", () => ({
    kind: "profile",
    profile: "lab",
    username: "admin",
  }));
  shell.answer("files_edit_open", () => OPENED);
  shell.answer("files_edit_save", () => SAVED);
  shell.answer("files_list", () => ({
    folder: "/flash",
    parent: "/",
    entries: [],
  }));
  profiles.vault = "unlocked";
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  profiles.vault = null;
});

async function connect() {
  shown = mount(FilesTab, { target, props: { host: "r1" } });
  await settle();
  events[0]!.onmessage({
    kind: "connected",
    kept: false,
    notice: null,
    listing: {
      folder: "/flash",
      parent: "/",
      entries: [
        {
          name: "running.cfg",
          kind: "file",
          size: 18,
          modified: 100,
          permissions: "rw-r--r--",
        },
        {
          name: "configs",
          kind: "folder",
          size: null,
          modified: 1,
          permissions: "rwxr-xr-x",
        },
      ],
    },
  });
  await settle();
  flushSync();
}

const click = async (selector: string) => {
  target.querySelector<HTMLElement>(selector)!.click();
  await settle();
  flushSync();
};

async function openEditor() {
  await connect();
  await click(
    "[data-files-entry='running.cfg'] [data-files-entry-action=edit]",
  );
}

async function type(text: string) {
  const area = target.querySelector<HTMLTextAreaElement>(
    "[data-files-editor-text]",
  )!;
  area.value = text;
  area.dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  flushSync();
}

const question = () =>
  target
    .querySelector("[data-files-editor-question]")
    ?.getAttribute("data-files-editor-question") ?? null;

test("only files have Edit, and it opens the file's path in the editor in place of the panes", async () => {
  await connect();
  expect(
    target.querySelector(
      "[data-files-entry='configs'] [data-files-entry-action=edit]",
    ),
  ).toBeNull();
  await click(
    "[data-files-entry='running.cfg'] [data-files-entry-action=edit]",
  );

  expect(shell.called("files_edit_open")[0]!.args).toEqual({
    id: 1,
    path: "/flash/running.cfg",
  });
  expect(target.querySelector("[data-files-panes]")).toBeNull();
  expect(
    target
      .querySelector("[data-files-editor]")!
      .getAttribute("data-files-editor"),
  ).toBe("open");
  expect(
    target.querySelector<HTMLTextAreaElement>("[data-files-editor-text]")!
      .value,
  ).toBe("hostname r1\nend\n");
  expect(target.querySelector("[data-files-editor-format]")!.textContent).toBe(
    "UTF-8, CRLF",
  );
  // Nothing to save yet.
  expect(
    target.querySelector<HTMLButtonElement>("[data-files-editor-action=save]")!
      .disabled,
  ).toBe(true);
});

test("a refused file says why and opens no editor text", async () => {
  shell.answer("files_edit_open", () => {
    throw "image.bin is a binary file (it holds NUL bytes): it is not opened";
  });
  await openEditor();
  expect(
    target.querySelector("[data-files-editor-refused]")!.textContent,
  ).toContain("binary file");
  expect(target.querySelector("[data-files-editor-text]")).toBeNull();
  await click("[data-files-editor-action=close]");
  expect(target.querySelector("[data-files-editor]")).toBeNull();
  expect(target.querySelector("[data-files-panes]")).not.toBeNull();
});

test("Save sends the text with the format and version it opened with, and the editor reads clean again", async () => {
  await openEditor();
  await type("hostname r2\nend\n");
  expect(
    target.querySelector("[data-files-editor-state]")!.textContent!.trim(),
  ).toBe("Unsaved changes");
  expect(unsavedEdit("r1")).toBe(true);

  await click("[data-files-editor-action=save]");
  expect(shell.called("files_edit_save")[0]!.args).toEqual({
    id: 1,
    path: "/flash/running.cfg",
    text: "hostname r2\nend\n",
    format: OPENED.format,
    opened: OPENED.version,
    options: { overwrite: false, direct: false },
  });
  expect(
    target.querySelector("[data-files-editor-state]")!.textContent!.trim(),
  ).toBe("Saved");
  expect(unsavedEdit("r1")).toBe(false);

  // The next save is judged against the version the last one gave.
  await type("hostname r3\n");
  await click("[data-files-editor-action=save]");
  expect(shell.called("files_edit_save")[1]!.args.opened).toEqual(
    SAVED.kind === "saved" ? SAVED.version : null,
  );
});

test("a file that changed on the device asks before it is overwritten, Cancel first", async () => {
  shell.answer("files_edit_save", (args) =>
    (args.options as { overwrite: boolean }).overwrite
      ? SAVED
      : { kind: "changed", reason: "it is 40 bytes on the device now" },
  );
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("changed");
  expect(
    target.querySelector("[data-files-editor-question]")!.textContent,
  ).toContain("40 bytes");
  expect(
    document.activeElement?.getAttribute("data-files-editor-confirm"),
  ).toBe("cancel");

  await click("[data-files-editor-confirm=cancel]");
  expect(question()).toBeNull();
  expect(shell.called("files_edit_save")).toHaveLength(1);

  await click("[data-files-editor-action=save]");
  await click("[data-files-editor-confirm=confirm]");
  expect(shell.called("files_edit_save")[2]!.args.options).toEqual({
    overwrite: true,
    direct: false,
  });
  expect(question()).toBeNull();
});

test("a file the device would not give back asks in its words, and is not said to have changed", async () => {
  shell.answer("files_edit_save", (args) =>
    (args.options as { overwrite: boolean }).overwrite
      ? SAVED
      : { kind: "unread", reason: "%Error 5 on flash:" },
  );
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("unread");
  const said = target.querySelector(
    "[data-files-editor-question]",
  )!.textContent;
  expect(said).toContain("%Error 5 on flash:");
  expect(said).not.toContain("changed on the device");
  expect(
    document.activeElement?.getAttribute("data-files-editor-confirm"),
  ).toBe("cancel");
  await click("[data-files-editor-confirm=confirm]");
  expect(shell.called("files_edit_save")[1]!.args.options).toEqual({
    overwrite: true,
    direct: false,
  });
  expect(question()).toBeNull();
});

test("a device that cannot rename asks before a direct write", async () => {
  shell.answer("files_edit_save", (args) =>
    (args.options as { direct: boolean }).direct
      ? {
          kind: "saved",
          version: SAVED.kind === "saved" ? SAVED.version : null,
          note: "written directly",
        }
      : { kind: "directOnly", reason: "this device cannot rename files" },
  );
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("direct");
  await click("[data-files-editor-confirm=confirm]");
  expect(shell.called("files_edit_save")[1]!.args.options).toEqual({
    overwrite: false,
    direct: true,
  });
  expect(target.querySelector("[data-files-editor-note]")!.textContent).toBe(
    "written directly",
  );
});

test("a changed file on a device that cannot rename is saved after two answers", async () => {
  // As the core answers: it looks for a change first.
  shell.answer("files_edit_save", (args) => {
    const options = args.options as { overwrite: boolean; direct: boolean };
    if (!options.overwrite) {
      return { kind: "changed", reason: "it is 40 bytes on the device now" };
    }
    return options.direct
      ? SAVED
      : { kind: "directOnly", reason: "this device cannot rename files" };
  });
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("changed");
  await click("[data-files-editor-confirm=confirm]");
  expect(question()).toBe("direct");
  await click("[data-files-editor-confirm=confirm]");
  expect(question()).toBeNull();
  expect(
    shell.called("files_edit_save").map((call) => call.args.options),
  ).toEqual([
    { overwrite: false, direct: false },
    { overwrite: true, direct: false },
    { overwrite: true, direct: true },
  ]);
  expect(unsavedEdit("r1")).toBe(false);
});

test("the answers are for one save: the next one asks again", async () => {
  shell.answer("files_edit_save", (args) => {
    const options = args.options as { overwrite: boolean; direct: boolean };
    if (!options.direct) {
      return { kind: "directOnly", reason: "this device cannot rename files" };
    }
    return options.overwrite
      ? SAVED
      : { kind: "changed", reason: "it is 40 bytes on the device now" };
  });
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  await click("[data-files-editor-confirm=confirm]");
  // Changed while the question was open.
  expect(question()).toBe("changed");
  await click("[data-files-editor-confirm=cancel]");
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("direct");
  await click("[data-files-editor-confirm=confirm]");
  await click("[data-files-editor-confirm=confirm]");
  await type("mine again\n");
  await click("[data-files-editor-action=save]");
  expect(
    shell.called("files_edit_save").map((call) => call.args.options),
  ).toEqual([
    { overwrite: false, direct: false },
    { overwrite: false, direct: true },
    { overwrite: false, direct: false },
    { overwrite: false, direct: true },
    { overwrite: true, direct: true },
    { overwrite: false, direct: false },
  ]);
});

test("a failed save shows the device's error in the editor and keeps the text", async () => {
  shell.answer("files_edit_save", () => {
    throw "permission denied: /flash/running.cfg";
  });
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=save]");
  expect(
    target.querySelector("[data-files-editor-error]")!.textContent,
  ).toContain("permission denied");
  expect(
    target.querySelector<HTMLTextAreaElement>("[data-files-editor-text]")!
      .value,
  ).toBe("mine\n");
  expect(unsavedEdit("r1")).toBe(true);
});

test("Close with unsaved changes asks first; Discard closes, Cancel keeps the text", async () => {
  await openEditor();
  await type("mine\n");
  await click("[data-files-editor-action=close]");
  expect(question()).toBe("discard");
  expect(
    document.activeElement?.getAttribute("data-files-editor-confirm"),
  ).toBe("cancel");
  await click("[data-files-editor-confirm=cancel]");
  expect(target.querySelector("[data-files-editor]")).not.toBeNull();

  await click("[data-files-editor-action=close]");
  await click("[data-files-editor-confirm=confirm]");
  expect(target.querySelector("[data-files-editor]")).toBeNull();
  expect(unsavedEdit("r1")).toBe(false);
});

test("a clean editor closes without asking", async () => {
  await openEditor();
  await click("[data-files-editor-action=close]");
  expect(target.querySelector("[data-files-editor]")).toBeNull();
});

test("on a production host Save asks first, Cancel focused, and writes only on Save", async () => {
  shown = mount(FileEditor, {
    target,
    props: {
      browser: 1,
      path: "/flash/running.cfg",
      host: "r1",
      production: true,
      onclose: () => {},
    },
  });
  await settle();
  flushSync();
  await type("mine" + String.fromCharCode(10));
  await click("[data-files-editor-action=save]");
  expect(question()).toBe("production");
  expect(
    target
      .querySelector("[data-files-editor-question]")!
      .getAttribute("data-environment"),
  ).toBe("production");
  expect(
    document.activeElement?.getAttribute("data-files-editor-confirm"),
  ).toBe("cancel");
  expect(shell.called("files_edit_save")).toHaveLength(0);

  await click("[data-files-editor-confirm=cancel]");
  expect(question()).toBeNull();
  expect(shell.called("files_edit_save")).toHaveLength(0);

  await click("[data-files-editor-action=save]");
  await click("[data-files-editor-confirm=confirm]");
  expect(shell.called("files_edit_save")).toHaveLength(1);
});
