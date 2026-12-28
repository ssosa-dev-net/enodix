// Dialogs and questions over the window (#628): they take the keyboard as
// they open, whatever has it, and give it back as they close.

import {
  createRawSnippet,
  flushSync,
  mount,
  unmount,
  type Component,
} from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import AddressCheck from "./AddressCheck.svelte";
import AgentForwardingCheck from "./AgentForwardingCheck.svelte";
import X11ForwardingCheck from "./X11ForwardingCheck.svelte";
import { CARD_HOLD_MS } from "./cardHold.svelte";
import ClosedTab from "./ClosedTab.svelte";
import ConfirmQuit from "./ConfirmQuit.svelte";
import Dialog from "./Dialog.svelte";
import HostKeyCheck from "./HostKeyCheck.svelte";
import type { DialogField, DialogRequest } from "./inventory.svelte";
import { askForKeys, giveKeys, keyMark, questionHasKeys } from "./keys";
import LoginQuestions from "./LoginQuestions.svelte";
import LogTicketQuestion from "./LogTicketQuestion.svelte";
import RemoteForwardCheck from "./RemoteForwardCheck.svelte";
import ServerDialog from "./ServerDialog.svelte";
import type { ServerMarker } from "./serve";
import SnippetVariables from "./SnippetVariables.svelte";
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

const DEVICE = { id: 1, name: "r1", host: "192.0.2.7", port: 22, through: [] };
/** What a session in a pane asks by itself, or late. */
const CARDS: [string, Component<any>, Record<string, unknown>][] = [
  [
    "a device's login question",
    LoginQuestions,
    {
      prompt: {
        id: 1,
        name: "",
        instructions: "",
        questions: [{ text: "Password: ", echo: false }],
        device: { host: "192.0.2.7", jumpHost: null },
      },
    },
  ],
  ["the locked vault", VaultUnlockCard, { reason: "r1 needs its login" }],
  [
    "a host key",
    HostKeyCheck,
    {
      question: {
        ...DEVICE,
        key: { algorithm: "ssh-rsa", fingerprint: "SHA256:abc" },
        stored: [],
        certificate: null,
        moved: null,
      },
    },
  ],
  ["agent forwarding", AgentForwardingCheck, { question: DEVICE }],
  [
    "X11 forwarding",
    X11ForwardingCheck,
    { question: { ...DEVICE, kind: "limited" } },
  ],
  [
    "a remote forward",
    RemoteForwardCheck,
    {
      question: {
        ...DEVICE,
        forward: "web",
        spec: "R 8080:127.0.0.1:3000",
        kind: "remote",
        listenAddress: "127.0.0.1",
        listenPort: 8080,
        listenLoopback: true,
        toHost: "127.0.0.1",
        toAddresses: ["127.0.0.1"],
        toPort: 3000,
        toLoopback: true,
      },
    },
  ],
  ["a ticket for the log", LogTicketQuestion, {}],
  [
    "a login's new address",
    AddressCheck,
    { changes: [], ongo() {}, onstop() {} },
  ],
];
/** What else can come in a pane after an answer of the core. */
const LATE: typeof CARDS = [
  [
    "a snippet's variables",
    SnippetVariables,
    {
      snippet: "vlan",
      target: "r1",
      names: ["id"],
      onsend() {},
      oncancel() {},
    },
  ],
  [
    "a restored tab",
    ClosedTab,
    {
      name: "r1",
      address: null,
      environment: null,
      focused: true,
      onconnect() {},
    },
  ],
];
/** Shows one of them in `target`. */
function ask([, card, props]: (typeof CARDS)[number], target: HTMLElement) {
  shown.push(mount(card, { target, props: { ready: true, ...props } }));
  flushSync();
  return target;
}
const place = (html = "") => {
  const made = document.body.appendChild(document.createElement("div"));
  made.innerHTML = html;
  return made;
};
/** Some take the keyboard only once they can be answered (#350). */
async function pastHolds() {
  await new Promise((done) => setTimeout(done, CARD_HOLD_MS + 50));
  flushSync();
  await settle();
}

test("what a session asks by itself leaves the keyboard to a dialog", async () => {
  const over = mount(UnlockVault, {
    target: document.body,
    props: { name: "app", onunlocked() {}, onstartedover() {} },
  });
  flushSync();
  // Someone types the master password as a pane connects.
  const field = focused();
  expect(field.getAttribute("type")).toBe("password");
  for (const card of [...CARDS, ...LATE]) {
    ask(card, place());
    expect(focused(), card[0]).toBe(field);
  }
  await pastHolds();
  expect(focused()).toBe(field);

  await unmount(over);
  await settle();
  const card = ask(CARDS[0], place());
  expect(card.contains(focused())).toBe(true);
});

/** A tab in a pane of its own, with `html` in it. */
function slot(html = "") {
  const made = place(html);
  made.className = "slot";
  made.dataset.tab = String(document.querySelectorAll(".slot").length);
  return made;
}

test("what a session asks by itself leaves the keyboard to another pane (#653)", async () => {
  // Someone types a password for one device as others connect.
  const field = slot("<input type=password>").querySelector("input")!;
  field.focus();
  for (const card of CARDS) {
    ask(card, slot());
    expect(focused(), card[0]).toBe(field);
  }
  await pastHolds();
  expect(focused()).toBe(field);
});

test("each has the keyboard at once in the pane it is in (#653)", async () => {
  for (const card of CARDS) {
    const pane = slot("<textarea></textarea>");
    pane.querySelector("textarea")!.focus();
    ask(card, pane);
    await pastHolds();
    expect(focused().tagName, card[0]).not.toBe("TEXTAREA");
    expect(pane.contains(focused()), card[0]).toBe(true);
  }
});

test("a dialog that closes over a card leaves it the keyboard (#653)", async () => {
  for (const [active, card] of [
    ["active", CARDS[0]],
    ["viewActive", CARDS[0]],
    ["active", LATE[0]],
  ] as const) {
    const pane = slot("<button>");
    pane.dataset[active] = "";
    const button = pane.querySelector("button")!;
    for (const gone of [false, true]) {
      button.focus();
      const oncancel = quitQuestion();
      ask(card, pane);
      const field = pane.querySelector("input")!;
      expect(focused().dataset.quit).toBe("cancel");
      // What had it before may have closed meanwhile.
      if (gone) button.remove();
      escape();
      await settle();
      expect(oncancel).toHaveBeenCalledOnce();
      expect(focused(), `${card[0]}, ${active}, ${gone}`).toBe(field);
      await unmount(shown.pop()!);
    }
    delete pane.dataset[active];
  }
});

test("the newer of two cards in a tab has the keyboard, unless it is under the other (#656)", () => {
  const pane = slot();
  ask(CARDS[0], pane);
  const [lower] = pane.querySelectorAll("input");
  expect(focused()).toBe(lower);
  ask(CARDS[0], pane);
  const [, upper] = pane.querySelectorAll("input");
  expect(focused()).toBe(upper);

  const under = pane.insertBefore(place(), pane.firstChild);
  ask(CARDS[0], under);
  expect(focused()).toBe(upper);

  // A form of the Files tab, "New folder" say.
  const form = place("<div role=dialog><input>");
  pane.append(form);
  const name = form.querySelector("input")!;
  name.focus();
  ask(CARDS[0], under);
  expect(focused()).toBe(name);
});

test("a card gets no keyboard while a form under the question is open (#653)", async () => {
  const pane = slot();
  pane.dataset.viewActive = "";
  const answer = pending<string | null>();
  dialog([], () => answer.promise);
  focused().click();
  flushSync();
  // A browser takes the focus from a button that is turned off.
  focused().blur();
  quitQuestion();
  ask(CARDS[0], pane);

  escape();
  await settle();
  expect(focused()).toBe(document.body);

  answer.resolve("the disk is full");
  await settle();
  flushSync();
  expect(focused().textContent).toBe("OK");
  // The form had it from a row that is gone.
  row.remove();
  escape();
  await settle();
  expect(pane.contains(focused())).toBe(true);
});

test("a dialog that closes gives the search over a card its keyboard back (#653)", async () => {
  const pane = slot("<div role=search><input>");
  const search = pane.querySelector("input")!;
  ask(CARDS[0], pane);
  search.focus();
  quitQuestion();
  escape();
  await settle();
  expect(focused()).toBe(search);
});

test("a question holds the keyboard for its own tab, and one of the window for all (#653)", () => {
  const [here, there] = [slot("<div role=dialog><button>"), slot()];
  here.querySelector("button")!.focus();
  expect([here, there].map(questionHasKeys)).toEqual([true, false]);

  place("<div role=dialog><button>").querySelector("button")!.focus();
  expect([here, there].map(questionHasKeys)).toEqual([true, true]);
  // What a script asks, say, left for a tab.
  place("<div role=alertdialog><button>").querySelector("button")!.focus();
  expect([here, there].map(questionHasKeys)).toEqual([false, false]);
});

test("nor from a question or a menu over another pane (#653)", () => {
  for (const role of ["dialog", "alertdialog", "menu"]) {
    // Close, which the user is about to press.
    const button = place(`<div role=${role}><button>`).querySelector("button")!;
    button.focus();
    ask(CARDS[0], slot());
    expect(focused(), role).toBe(button);
  }
});

test("a login question takes no field of the window, unless its tab was asked for (#653)", () => {
  // Enter on a host's row, which has the keyboard still.
  const opened = ask(CARDS[0], slot());
  expect(opened.contains(focused())).toBe(true);

  // The search of the tree, in which a host was opened, or is looked for.
  const search = place("<input type=text>").querySelector("input")!;
  search.focus();
  const pane = slot();
  pane.dataset.active = "true";
  ask(CARDS[0], pane);
  expect(focused()).toBe(search);

  askForKeys();
  ask(CARDS[0], slot());
  expect(focused(), "another tab was asked for").toBe(search);
  ask(CARDS[0], pane);
  expect(pane.contains(focused())).toBe(true);
});
