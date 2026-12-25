// A dialog closed while its edit is still written (#494): the edit goes on,
// and what came of it reaches the user another way.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import Dialog from "./Dialog.svelte";
import { pending, settle, type Pending } from "../test/shell";

let shown: ReturnType<typeof mount> | null = null;
let edit: Pending<string | null>;
const onclose = vi.fn();
const onfailedlater = vi.fn();

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  onclose.mockReset();
  onfailedlater.mockReset();
});

const button = (type: string) =>
  document.body.querySelector<HTMLButtonElement>(`button[type=${type}]`)!;

/** The dialog with its edit under way. */
async function confirmed() {
  edit = pending();
  shown = mount(Dialog, {
    target: document.body,
    props: {
      request: {
        title: "New folder",
        fields: [],
        confirm: "Create",
        onconfirm: () => edit.promise,
      },
      onclose,
      onfailedlater,
    },
  });
  flushSync();
  expect(button("button").textContent).toBe("Cancel");
  button("submit").click();
  flushSync();
}

test("a dialog open until its edit is done says why it failed, or closes", async () => {
  await confirmed();
  expect(button("submit").disabled).toBe(true);
  expect(button("button").textContent).toBe("Close");
  edit.resolve("the folder is there already");
  await settle();
  flushSync();
  expect(document.body.textContent).toContain("the folder is there already");
  expect(onclose).not.toHaveBeenCalled();

  edit = pending();
  button("submit").click();
  edit.resolve(null);
  await settle();
  expect(onclose).toHaveBeenCalledOnce();
  expect(onfailedlater).not.toHaveBeenCalled();
});

test("a failure after it closed is told, and no other dialog is closed", async () => {
  await confirmed();
  await unmount(shown!);
  shown = null;
  edit.resolve("the disk is full");
  await settle();
  expect(onfailedlater).toHaveBeenCalledExactlyOnceWith("the disk is full");
  expect(onclose).not.toHaveBeenCalled();
});

test("nothing more is said of an edit that worked after it closed", async () => {
  await confirmed();
  await unmount(shown!);
  shown = null;
  edit.resolve(null);
  await settle();
  expect(onfailedlater).not.toHaveBeenCalled();
  expect(onclose).not.toHaveBeenCalled();
});
