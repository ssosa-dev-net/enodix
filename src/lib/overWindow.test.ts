// Dialogs and questions over the window (#628): they take the keyboard as
// they open, whatever has it, and give it back as they close.

import { createRawSnippet, flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import ConfirmQuit from "./ConfirmQuit.svelte";
import Dialog from "./Dialog.svelte";
import type { DialogField, DialogRequest } from "./inventory.svelte";
import { askForKeys, giveKeys, keyMark } from "./keys";
import ServerDialog from "./ServerDialog.svelte";
import type { ServerMarker } from "./serve";
import TftpPanel from "./TftpPanel.svelte";
import UnlockVault from "./UnlockVault.svelte";
import VaultUnlockCard from "./VaultUnlockCard.svelte";

/** What has the keyboard before: a host's row, say. */
let row: HTMLButtonElement;
let shell: FakeShell;
const shown: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
  row = document.createElement("button");
  document.body.append(row);
  row.focus();
});

afterEach(async () => {
  for (const each of shown.splice(0)) await unmount(each);
  document.body.innerHTML = "";
});

const NAME: DialogField = { name: "name", label: "Name", value: "r1" };

/** Opens a dialog with `fields`; closing it takes it from the page. */
function dialog(
  fields: DialogField[],
  onconfirm: DialogRequest["onconfirm"] = () => Promise.resolve(null),
) {
  const onclose = vi.fn(() => {
    shown.splice(shown.indexOf(opened), 1);
    void unmount(opened);
  });
  const opened = mount(Dialog, {
    target: document.body,
    props: {
      request: { title: "Host", fields, confirm: "OK", onconfirm },
      onclose,
    },
  });
  shown.push(opened);
  flushSync();
  return onclose;
}

function quitQuestion() {
  const oncancel = vi.fn(() => {
    shown.splice(shown.indexOf(opened), 1);
    void unmount(opened);
  });
  const opened = mount(ConfirmQuit, {
    target: document.body,
    props: { product: "app", live: 1, elsewhere: 0, onquit() {}, oncancel },
  });
  shown.push(opened);
  flushSync();
  return oncancel;
}

const focused = () => document.activeElement as HTMLElement;
const escape = (more: KeyboardEventInit = {}) =>
  focused().dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true, ...more }),
  );
/** What is over everything else, by its title. */
const topmost = () =>
  [...document.querySelectorAll<HTMLElement>("[role=dialog]")]
    .filter((each) => each.style.zIndex !== "")
    .sort((a, b) => Number(a.style.zIndex) - Number(b.style.zIndex))
    .at(-1)
    ?.querySelector("h1, h2")?.textContent;

test("a dialog takes the keyboard from a row of the tree", async () => {
  for (const [fields, takes] of [
    [[NAME], "INPUT"],
    [[{ ...NAME, options: [{ value: "r1", label: "r1" }] }], "SELECT"],
    [[{ ...NAME, multiline: true }], "TEXTAREA"],
    // Nothing to fill in: Enter confirms, and does not press the row.
    [[], "BUTTON"],
  ] as [DialogField[], string][]) {
    const onclose = dialog(fields);
    expect(focused().tagName).toBe(takes);
    expect(focused().closest("[role=dialog]")).not.toBeNull();

    escape();
    await settle();

    expect(onclose).toHaveBeenCalledOnce();
    expect(focused()).toBe(row);
  }
});

test("a dialog whose answer is refused has the keyboard again", async () => {
  const answer = pending<string | null>();
  dialog([], () => answer.promise);
  focused().click();
  flushSync();
  // A browser takes the focus from a button that is turned off.
  focused().blur();

  answer.resolve("the disk is full");
  await settle();
  flushSync();

  expect(document.querySelector("[role=alert]")?.textContent).toBe(
    "the disk is full",
  );
  expect(focused().textContent).toBe("OK");
});

test("Escape is for the newest alone, wherever the keyboard is", async () => {
  const onclose = dialog([NAME]);
  const field = focused() as HTMLInputElement;
  field.value = "core-1";
  const oncancel = quitQuestion();
  expect(focused().dataset.quit).toBe("cancel");

  // Not in the question: a click beside its buttons, say.
  focused().blur();
  escape();
  await settle();

  expect(oncancel).toHaveBeenCalledOnce();
  expect(onclose).not.toHaveBeenCalled();
  expect(focused()).toBe(field);
  expect(field.value).toBe("core-1");

  escape();
  await settle();
  expect(onclose).toHaveBeenCalledOnce();
  expect(focused()).toBe(row);
});

test("the newest lies over the others, also one that came late", async () => {
  dialog([NAME]);
  quitQuestion();
  expect(topmost()).toBe("Close app?");

  // The answer to a key pressed before the question, say.
  const onclose = dialog([]);
  expect(topmost()).toBe("Host");
  escape();
  await settle();
  expect(onclose).toHaveBeenCalledOnce();
  expect(topmost()).toBe("Close app?");
  expect(focused().dataset.quit).toBe("cancel");
});

test("a dialog that closes under a question leaves the keyboard there", async () => {
  const answer = pending<string | null>();
  const onclose = dialog([NAME], () => answer.promise);
  document.querySelector<HTMLElement>("[type=submit]")!.click();
  quitQuestion();
  // A click on the question's text.
  focused().blur();

  answer.resolve(null);
  await settle();
  expect(onclose).toHaveBeenCalledOnce();
  expect(focused()).toBe(document.body);

  // Then it goes back to what had it before both.
  escape();
  await settle();
  expect(focused()).toBe(row);
});

test("a dialog refused under a question leaves the keyboard there", async () => {
  const answer = pending<string | null>();
  dialog([NAME], () => answer.promise);
  const field = focused();
  document.querySelector<HTMLElement>("[type=submit]")!.click();
  quitQuestion();
  focused().blur();

  answer.resolve("the disk is full");
  await settle();
  expect(focused()).toBe(document.body);
  escape();
  await settle();
  expect(focused()).toBe(field);
});

test("a key still held does nothing more", async () => {
  const onclose = dialog([NAME]);
  const oncancel = quitQuestion();
  escape();
  await settle();
  expect(oncancel).toHaveBeenCalledOnce();

  escape({ repeat: true });
  await settle();
  expect(onclose).not.toHaveBeenCalled();

  escape();
  await settle();
  expect(onclose).toHaveBeenCalledOnce();
  const onkeydown = vi.fn();
  row.addEventListener("keydown", onkeydown);
  escape({ repeat: true });
  expect(onkeydown).not.toHaveBeenCalled();
  escape();
  escape({ repeat: true });
  expect(onkeydown).toHaveBeenCalledTimes(2);
});

test("the unlock screen is over a dialog, with Escape", async () => {
  const onclose = dialog([NAME]);
  const field = focused();
  const props = { name: "app", onunlocked() {}, onstartedover() {} };
  const screen = mount(UnlockVault, { target: document.body, props });
  flushSync();
  expect(topmost()).toBe("app");
  expect(focused().getAttribute("name")).toBe("vault-unlock-password");

  document.querySelector<HTMLElement>("[data-unlock=start-over]")!.click();
  flushSync();
  expect(topmost()).toBe("Start over?");
  escape();
  flushSync();
  expect(topmost()).toBe("app");
  escape();
  expect(onclose).not.toHaveBeenCalled();

  await unmount(screen);
  await settle();
  expect(focused()).toBe(field);
});

test("a wrong master password leaves the keyboard in its field", async () => {
  const target = document.body;
  const on = { onunlocked() {}, onstartedover() {}, oncancel() {} };
  for (const open of [
    () => mount(UnlockVault, { target, props: { name: "app", ...on } }),
    () =>
      mount(VaultUnlockCard, {
        target,
        props: { reason: "r", window: true, ...on },
      }),
  ]) {
    const refusal = pending();
    shell.answer("vault_unlock", () => refusal.promise);
    const opened = open();
    flushSync();
    const field = focused() as HTMLInputElement;
    expect(field.type).toBe("password");
    field.value = "wrong";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
    field.form!.requestSubmit();
    flushSync();
    // A browser takes the focus from a field that is turned off.
    expect(field.disabled).toBe(true);
    field.blur();

    refusal.reject({ kind: "wrongPassword", message: "wrong" });
    await settle();
    flushSync();
    await settle();
    expect(document.querySelector("[role=alert]")).not.toBeNull();
    expect(focused()).toBe(field);
    await unmount(opened);
  }
});

test("giving the keyboard back is no move of it, and takes it from nobody", async () => {
  quitQuestion();
  const asked = keyMark();
  escape();
  await settle();
  expect(focused()).toBe(row);
  expect(keyMark()).toBe(asked);

  // The app put it elsewhere as the question closed.
  const other = document.body.appendChild(document.createElement("input"));
  quitQuestion();
  escape();
  other.focus();
  await settle();
  expect(focused()).toBe(other);
});

test("a terminal takes no keyboard under a question", async () => {
  quitQuestion();
  askForKeys();
  expect(giveKeys(row)).toBe(false);
  expect(focused().dataset.quit).toBe("cancel");
});

test("a delete that asks late is not confirmed by a key meant for elsewhere", async () => {
  const danger = (asked: number) => {
    const onclose = vi.fn(() => {
      shown.splice(shown.indexOf(opened), 1);
      void unmount(opened);
    });
    const opened = mount(Dialog, {
      target: document.body,
      props: {
        request: {
          title: "Delete folder",
          fields: [],
          confirm: "Delete 3 files",
          danger: true,
          asked,
          onconfirm: () => Promise.resolve(null),
        },
        onclose,
      },
    });
    shown.push(opened);
    flushSync();
  };

  danger(keyMark());
  expect(focused().textContent).toBe("Delete 3 files");
  escape();
  await settle();

  const asked = keyMark();
  // Clicked and typed in before the core answered.
  document.body.appendChild(document.createElement("textarea")).focus();
  danger(asked);
  expect(focused().textContent).toBe("Cancel");
});

test("the panel of a temporary server takes the keyboard", async () => {
  // What it offers is not known yet.
  shell.answer("tftp_offer", () => pending().promise);
  const opened = mount(TftpPanel, {
    target: document.body,
    props: { onclose() {} },
  });
  shown.push(opened);
  await settle();
  flushSync();

  expect(focused().getAttribute("name")).toBe("tftp-folder");
});

test("the panel keeps the keyboard once the server was stopped", () => {
  const props = reactiveProps({
    marker: "tftp" as ServerMarker,
    title: "TFTP server",
    busy: false,
    onclose() {},
    children: createRawSnippet(() => ({
      render: () => "<button data-stop>Stop</button>",
    })),
  });
  shown.push(mount(ServerDialog, { target: document.body, props }));
  flushSync();
  document.querySelector<HTMLElement>("[data-stop]")!.focus();

  props.busy = true;
  flushSync();
  // Its button is off meanwhile, and then gone.
  document.querySelector("[data-stop]")!.remove();
  props.busy = false;
  flushSync();

  expect(focused().dataset.dialog).toBe("tftp");
});
