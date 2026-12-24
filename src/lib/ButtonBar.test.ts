// The button bar (`ButtonBar.svelte`, #107). A click reports the snippet's
// name to the window, which sends it by `sendSnippet`: the function a key
// bound to the snippet, the palette and the Snippets view call, so a text
// snippet goes through `pasteText` and one with steps through the steps'
// own gates. The bar never sends anything itself.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import ButtonBar from "./ButtonBar.svelte";
import type { HostButton } from "./workspace";
import { inventory } from "./inventory.svelte";
import { fakeShell, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";
import { askForKeys } from "./keys";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

const BUTTONS: HostButton[] = [
  {
    pin: "show version",
    source: { kind: "host" },
    snippet: { name: "Show version", firstLine: "show version", steps: null },
    problem: null,
  },
  {
    pin: "Save",
    source: { kind: "folder", path: "Europe" },
    snippet: { name: "Save", firstLine: "", steps: 2 },
    problem: null,
  },
  {
    pin: "Gone",
    source: { kind: "platform", name: "eos" },
    snippet: null,
    problem: "The workspace has no snippet named Gone.",
  },
];

beforeEach(() => {
  shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("snippet_buttons", () => BUTTONS);
  shell.answer("session_buttons", () => BUTTONS);
});

afterEach(() => {
  inventory.workspace = null;
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

let keysGiven = 0;
/** The mark the bar handed back with the keys, last time. */
let keysMark: number | null = null;
let folded: boolean[] = [];

async function show(
  source: ComponentSource,
  sent: string[] = [],
  hidden = false,
  onsend: (name: string) => void | Promise<void> = (name) =>
    void sent.push(name),
): Promise<string[]> {
  keysGiven = 0;
  folded = [];
  component = mount(ButtonBar, {
    target: document.body,
    props: {
      source,
      onsend,
      onkeys: (mark: number) => {
        keysGiven += 1;
        keysMark = mark;
      },
      hidden,
      onhidden: (value: boolean) => folded.push(value),
    },
  });
  flushSync();
  await new Promise((resolve) => setTimeout(resolve, 0));
  flushSync();
  return sent;
}

type ComponentSource = { host: string | null } | { session: number } | null;

const button = (pin: string) =>
  document.querySelector<HTMLButtonElement>(`[data-button="${pin}"]`);

describe("the bar", () => {
  test("shows a button for each pin, in order, named as the snippet is", async () => {
    await show({ host: "Europe/r1.yaml" });
    expect(shell.called("snippet_buttons")[0]?.args).toEqual({
      workspace: "/ws",
      host: "Europe/r1.yaml",
    });
    const names = [...document.querySelectorAll("[data-button]")].map((b) =>
      b.textContent?.trim(),
    );
    // A pin that matched a snippet ignoring case shows its real name.
    expect(names).toEqual(["Show version", "Save", "Gone"]);
  });

  test("a session window asks by session", async () => {
    await show({ session: 7 });
    expect(shell.called("session_buttons")[0]?.args).toEqual({ id: 7 });
  });

  test("is not there without a source or without pins", async () => {
    await show(null);
    expect(document.querySelector("[data-button-bar]")).toBeNull();
    unmount(component!);
    shell.answer("snippet_buttons", () => []);
    await show({ host: "Europe/r2.yaml" });
    expect(document.querySelector("[data-button-bar]")).toBeNull();
    expect(document.querySelector("[data-button-bar-folded]")).toBeNull();
  });
});

describe("a click", () => {
  test("hands the snippet's name to the window, which sends it as a key does", async () => {
    const sent = await show({ host: "Europe/r1.yaml" });
    button("show version")!.click();
    button("Save")!.click();
    // The snippet's own name, whatever case the pin was written in: the
    // name `sendSnippet` expands, and the steps path takes when it has steps.
    expect(sent).toEqual(["Show version", "Save"]);
    // The bar sends nothing to the shell by itself.
    expect(
      shell.calls
        .map((call) => call.command)
        .filter((command) => command !== "snippet_buttons"),
    ).toEqual([]);
  });

  test("on a pin naming no snippet does nothing, and says why", async () => {
    const sent = await show({ host: "Europe/r1.yaml" });
    const gone = button("Gone")!;
    expect(gone.getAttribute("aria-disabled")).toBe("true");
    expect(gone.title).toBe("The workspace has no snippet named Gone.");
    gone.click();
    expect(sent).toEqual([]);
  });

  test("shows the snippet's first line or its steps as the tooltip", async () => {
    await show({ host: "Europe/r1.yaml" });
    expect(button("show version")!.title).toBe("show version");
    expect(button("Save")!.title).toBe("2 steps");
    expect(button("Save")!.dataset.buttonSteps).toBe("2");
  });

  test("buttons are real buttons: reachable by the keyboard", async () => {
    await show({ host: "Europe/r1.yaml" });
    for (const each of document.querySelectorAll("[data-button]")) {
      expect(each.tagName).toBe("BUTTON");
      expect((each as HTMLButtonElement).disabled).toBe(false);
    }
    expect(
      document.querySelector("[data-button-bar]")?.getAttribute("role"),
    ).toBe("toolbar");
  });
});

describe("keys", () => {
  test("a mouse press on a button does not move the focus off the terminal", async () => {
    await show({ host: "Europe/r1.yaml" });
    const terminal = document.createElement("textarea");
    document.body.append(terminal);
    terminal.focus();
    const down = new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
    });
    button("show version")!.dispatchEvent(down);
    // The default action of a mouse press is what moves the focus.
    expect(down.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(terminal);
  });

  test("after a send, on every path, the terminal gets the keys back", async () => {
    await show({ host: "Europe/r1.yaml" });
    button("show version")!.click();
    await Promise.resolve();
    await Promise.resolve();
    expect(keysGiven).toBe(1);
    unmount(component!);
    // A send that fails still hands the keys back.
    await show({ host: "Europe/r1.yaml" }, [], false, async () => {
      throw new Error("refused");
    });
    button("show version")!.click();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(keysGiven).toBe(1);
  });

  test("a user who moves the keys while a send waits keeps them (#141)", async () => {
    let finish: () => void = () => {};
    await show(
      { host: "Europe/r1.yaml" },
      [],
      false,
      () => new Promise<void>((resolve) => (finish = resolve)),
    );
    button("show version")!.click();
    // The user clicks into another field while the send waits.
    const field = document.body.appendChild(document.createElement("input"));
    field.focus();
    finish();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(keysGiven).toBe(1);
    // The mark predates the move, so asking with it takes nothing.
    expect(askForKeys(keysMark!)).toBe(false);
    field.remove();
  });

  test("a pin naming no snippet gives no keys and sends nothing", async () => {
    await show({ host: "Europe/r1.yaml" });
    button("Gone")!.click();
    await Promise.resolve();
    expect(keysGiven).toBe(0);
  });
});

describe("a change of the workspace", () => {
  const edited: HostButton[] = [
    {
      pin: "Fresh",
      source: { kind: "host" },
      snippet: { name: "Fresh", firstLine: "show clock", steps: null },
      problem: null,
    },
  ];

  async function settle() {
    await new Promise((resolve) => setTimeout(resolve, 10));
    flushSync();
  }

  const names = () =>
    [...document.querySelectorAll("[data-button]")].map((b) =>
      b.textContent?.trim(),
    );

  test.each([
    ["the main window (a host)", { host: "Europe/r1.yaml" }],
    ["a session window (a session)", { session: 7 }],
  ])("reloads the bar in %s", async (_name, source) => {
    await show(source);
    expect(names()).toContain("Save");
    shell.answer("snippet_buttons", () => edited);
    shell.answer("session_buttons", () => edited);
    await shell.emit("workspace-changed", { root: "w", revision: 5 });
    await settle();
    expect(names()).toEqual(["Fresh"]);
  });

  test("reloads when the window comes to the front", async () => {
    await show({ session: 7 });
    shell.answer("session_buttons", () => edited);
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(names()).toEqual(["Fresh"]);
  });
});

describe("hiding the bar", () => {
  test("a strip reports the fold, and the strip brings it back", async () => {
    await show({ host: "Europe/r1.yaml" });
    document
      .querySelector<HTMLButtonElement>("[data-button-bar-hide]")!
      .click();
    expect(folded).toEqual([true]);
    // The window keeps the choice: a folded bar is a strip.
    unmount(component!);
    await show({ host: "Europe/r1.yaml" }, [], true);
    expect(document.querySelector("[data-button-bar]")).toBeNull();
    expect(button("Save")).toBeNull();
    document
      .querySelector<HTMLButtonElement>("[data-button-bar-show]")!
      .click();
    expect(folded).toEqual([false]);
  });
});
