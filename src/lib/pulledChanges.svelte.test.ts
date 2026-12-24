// What a git pull brought while the window still showed the version before
// (#596): the core refuses to write over it and says what the file holds, and
// the window lets the user choose.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";
import FolderDescription from "./FolderDescription.svelte";
import {
  inventory,
  removeSnippet,
  renameJob,
  setWorkspace,
} from "./inventory.svelte";
import type { SavedJob } from "./jobs";
import type { WorkspaceView } from "./workspace";

const WS = rootAt("C:/net");

let shell: FakeShell;
const mounted: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
  setWorkspace(null);
  inventory.workspace = { root: WS, revision: 1 } as unknown as WorkspaceView;
});

afterEach(() => {
  for (const each of mounted.splice(0)) void unmount(each);
  inventory.dialog = null;
  inventory.editError = null;
  setWorkspace(null);
  document.body.innerHTML = "";
});

const changedTo = (now: unknown) => ({
  changedOnDisk: { why: "it was changed outside the app", now },
});

const job = (name: string, snippet: string): SavedJob => ({
  name,
  step: { kind: "snippet", name: snippet } as SavedJob["step"],
  target: { kind: "folder", path: "" },
});

test("a renamed job keeps what a pull changed in it", async () => {
  const pulled = job("Greet", "Bye");
  shell.answer("saved_job_save", ({ shown }) => {
    if ((shown as SavedJob).step.kind !== "snippet") throw "not a snippet";
    if (JSON.stringify(shown) !== JSON.stringify(pulled))
      throw changedTo(pulled);
    return { workspace: inventory.workspace, result: null };
  });
  renameJob(job("Greet", "Hello"));
  expect(await inventory.dialog!.onconfirm({ name: "Welcome" })).toBeNull();
  const saved = shell.called("saved_job_save");
  expect(saved).toHaveLength(2);
  expect(saved[1].args.job).toMatchObject({
    name: "Welcome",
    step: { name: "Bye" },
  });
});

test("a job a pull removed is not renamed, and the dialog says why", async () => {
  shell.answer("saved_job_save", () => {
    throw changedTo(null);
  });
  renameJob(job("Greet", "Hello"));
  expect(await inventory.dialog!.onconfirm({ name: "Welcome" })).toBe(
    "it was changed outside the app",
  );
  expect(shell.called("saved_job_save")).toHaveLength(1);
});

test("a delete names the entry as it was when the question was asked", async () => {
  const snippet = { name: "NTP", group: null, text: "ntp server 1" };
  shell.answer("snippet_delete", () => {
    throw changedTo({ ...snippet, text: "ntp server 2" });
  });
  removeSnippet(snippet);
  expect(await inventory.dialog!.onconfirm({})).toBe(
    "it was changed outside the app",
  );
  expect(shell.called("snippet_delete")[0].args.shown).toEqual(snippet);
});

/** The description form of a folder whose file says `file.text`, which a save
 * is compared with and written to. */
function description(file: { text: string | null }) {
  shell.answer("folder_set_description", ({ shown, description }) => {
    if ((shown || null) !== file.text) throw changedTo(file.text);
    file.text = description as string | null;
    props.description = file.text;
    const revision = inventory.workspace!.revision + 1;
    return { workspace: { root: WS, revision }, result: null };
  });
  const props = $state({
    workspace: WS,
    path: "Madrid",
    description: file.text,
  });
  const component = mount(FolderDescription, { target: document.body, props });
  mounted.push(component);
  flushSync();
  return { props, component };
}

const box = () =>
  document.querySelector<HTMLTextAreaElement>("[name=folder-description]")!;
const choice = (keep: "mine" | "theirs") =>
  document.querySelector<HTMLButtonElement>(`[data-changed-keep=${keep}]`);

function type(text: string) {
  box().value = text;
  box().dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

async function leave() {
  box().dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  flushSync();
}

test("a description is saved over the one shown", async () => {
  const file = { text: "Spain" as string | null };
  description(file);
  type("Madrid");
  await leave();
  expect(shell.called("folder_set_description")[0].args).toEqual({
    workspace: WS,
    path: "Madrid",
    shown: "Spain",
    description: "Madrid",
  });
  expect(file.text).toBe("Madrid");
  expect(box().value).toBe("Madrid");
  expect(choice("mine")).toBeNull();
});

for (const keep of ["mine", "theirs"] as const)
  test(`a description a pull changed is the user's to choose: ${keep}`, async () => {
    const file = { text: "Spain" as string | null };
    description(file);
    file.text = "Pulled";
    type("Typed");
    await leave();
    expect(file.text).toBe("Pulled");
    expect(box().value).toBe("Typed");

    choice(keep)!.click();
    await settle();
    flushSync();
    expect(file.text).toBe(keep === "mine" ? "Typed" : "Pulled");
    expect(box().value).toBe(file.text);
    expect(choice("mine")).toBeNull();
  });

test("a description not being edited follows a pull; one being typed does not", async () => {
  const file = { text: "Spain" as string | null };
  const { props } = description(file);
  const reloaded = (text: string, revision: number) => {
    file.text = text;
    props.description = text;
    inventory.workspace = {
      root: WS,
      revision,
    } as unknown as WorkspaceView;
    flushSync();
  };
  reloaded("Pulled", 2);
  expect(box().value).toBe("Pulled");

  type("Typed");
  reloaded("Pulled again", 3);
  expect(box().value).toBe("Typed");
  // Leaving the box to choose saves nothing over it.
  await leave();
  expect(shell.called("folder_set_description")).toEqual([]);
  choice("theirs")!.click();
  flushSync();
  expect(box().value).toBe("Pulled again");
});

test("what is typed on during a save goes once the box is left again", async () => {
  const file = { text: "Spain" as string | null };
  description(file);
  type("Madrid");
  box().dispatchEvent(new Event("change", { bubbles: true }));
  type("Madrid, Sp");
  await settle();
  flushSync();
  expect(file.text).toBe("Madrid");
  expect(box().value).toBe("Madrid, Sp");
  expect(choice("mine")).toBeNull();

  type("Madrid, Spain");
  await leave();
  expect(file.text).toBe("Madrid, Spain");
});

test("the box left again during a save is saved after it", async () => {
  const file = { text: "Spain" as string | null };
  description(file);
  for (const [first, second] of [
    ["Madrid", "Lisbon"],
    ["Porto", "Vigo"],
  ]) {
    type(first);
    box().dispatchEvent(new Event("change", { bubbles: true }));
    type(second);
    await leave();
    await settle();
    expect(file.text).toBe(second);
  }
  expect(shell.called("folder_set_description")).toHaveLength(4);
});

test("the box left again during a save is saved though the details close", async () => {
  const file = { text: "Spain" as string | null };
  const { props, component } = description(file);
  type("Madrid");
  box().dispatchEvent(new Event("change", { bubbles: true }));
  type("Lisbon");
  box().dispatchEvent(new Event("change", { bubbles: true }));
  // Another folder is clicked, whose details read the same props.
  props.path = "Paris";
  mounted.splice(0);
  await unmount(component);
  await vi.waitFor(() => expect(file.text).toBe("Lisbon"));
  expect(
    shell.called("folder_set_description").map(({ args }) => args.path),
  ).toEqual(["Madrid", "Madrid"]);
  expect(inventory.editError).toBeNull();
});

test("leaving the details without choosing says the text was not saved", async () => {
  const file = { text: "Spain" as string | null };
  const { component } = description(file);
  file.text = "Pulled";
  type("Typed");
  await leave();
  expect(choice("mine")).not.toBeNull();
  mounted.splice(0);
  await unmount(component);
  expect(inventory.editError).toContain("Madrid was not saved");
});

test("a refusal that comes after the details closed is said in the panel", async () => {
  const file = { text: "Spain" as string | null };
  const { component } = description(file);
  file.text = "Pulled";
  type("Typed");
  box().dispatchEvent(new Event("change", { bubbles: true }));
  mounted.splice(0);
  void unmount(component);
  await vi.waitFor(() =>
    expect(inventory.editError).toBe("it was changed outside the app"),
  );
  expect(file.text).toBe("Pulled");
});
