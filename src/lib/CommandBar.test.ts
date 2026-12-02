// The command window (`CommandBar.svelte`, #119). The bar holds a text and
// reports the send: nothing is sent before Enter, Shift+Enter writes a new
// line, Up and Down walk what was sent, and a target that reaches nothing
// is not sent to. How the window sends (the paste path, the plans) is
// checked where it is: `groupPaste.test.ts` and the smoke test.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import CommandBar, { type Reach } from "./CommandBar.svelte";
import {
  CommandWindow,
  HISTORY_LIMIT,
  commandText,
  type CommandTarget,
} from "./commandWindow.svelte";

let component: ReturnType<typeof mount> | null = null;
let cmd: CommandWindow;
let sent: { text: string; target: CommandTarget }[];
let closed: number;

const READY: Record<CommandTarget, Reach> = {
  session: { count: 1, why: null },
  group: { count: 3, why: null },
  shown: { count: 2, why: null },
};

beforeEach(() => {
  cmd = new CommandWindow();
  sent = [];
  closed = 0;
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function show(reach: Record<CommandTarget, Reach> = READY) {
  component = mount(CommandBar, {
    target: document.body,
    props: {
      cmd,
      reach,
      onsend: (text: string, target: CommandTarget) =>
        void sent.push({ text, target }),
      onclose: () => (closed += 1),
    },
  });
  flushSync();
}

const field = () =>
  document.querySelector<HTMLTextAreaElement>("[data-command-input]")!;

function write(text: string) {
  field().value = text;
  field().dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function press(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  field().dispatchEvent(event);
  flushSync();
  return event;
}

describe("sending", () => {
  test("nothing is sent while the line is written, only on Enter", () => {
    show();
    write("show vers");
    write("show version");
    expect(sent).toEqual([]);
    const enter = press("Enter");
    expect(enter.defaultPrevented).toBe(true);
    // The line's own break goes with it: Enter in the field is Enter on
    // the device.
    expect(sent).toEqual([{ text: "show version\n", target: "session" }]);
    // The field is empty for the next one, and what was sent is kept.
    expect(field().value).toBe("");
    expect(cmd.history).toEqual(["show version"]);
  });

  test("Shift+Enter writes a new line and sends nothing", () => {
    show();
    write("conf t");
    const event = press("Enter", { shiftKey: true });
    expect(event.defaultPrevented).toBe(false);
    expect(sent).toEqual([]);
    write("conf t\nhostname r1");
    press("Enter");
    expect(sent).toEqual([
      { text: "conf t\nhostname r1\n", target: "session" },
    ]);
  });

  test("the Send button sends the same", () => {
    show();
    write("show clock");
    document.querySelector<HTMLButtonElement>("[data-command-send]")!.click();
    expect(sent).toEqual([{ text: "show clock\n", target: "session" }]);
  });

  test("an empty field sends a bare Enter and is not remembered", () => {
    show();
    press("Enter");
    expect(sent).toEqual([{ text: "\n", target: "session" }]);
    expect(cmd.history).toEqual([]);
  });

  test("the text goes where the target says", () => {
    show();
    for (const target of ["group", "shown", "session"] as const) {
      document
        .querySelector<HTMLInputElement>(
          `[data-command-target-option=${target}]`,
        )!
        .click();
      flushSync();
      expect(
        document
          .querySelector("[data-command-window]")!
          .getAttribute("data-command-target"),
      ).toBe(target);
      write(`to ${target}`);
      press("Enter");
    }
    expect(sent.map((each) => each.target)).toEqual([
      "group",
      "shown",
      "session",
    ]);
  });

  test("the targets show how many sessions they reach", () => {
    show();
    const count = (target: string) =>
      document
        .querySelector(`[data-command-target-option=${target}]`)!
        .getAttribute("data-command-target-count");
    expect(count("group")).toBe("3");
    expect(count("shown")).toBe("2");
  });

  test("a target that reaches nothing is not sent to, and says why", () => {
    show({
      ...READY,
      group: { count: 3, why: "The active session is not in the group." },
    });
    document
      .querySelector<HTMLInputElement>("[data-command-target-option=group]")!
      .click();
    flushSync();
    write("show version");
    press("Enter");
    expect(sent).toEqual([]);
    // The text stays, to be sent to another target.
    expect(field().value).toBe("show version");
    expect(
      document.querySelector("[data-command-send]")!.hasAttribute("disabled"),
    ).toBe(true);
    expect(document.querySelector("[data-command-why]")!.textContent).toContain(
      "not in the group",
    );
  });

  test("a send that could not be made keeps the text in the field", () => {
    component = mount(CommandBar, {
      target: document.body,
      props: {
        cmd,
        reach: READY,
        onsend: () => false,
        onclose: () => {},
      },
    });
    flushSync();
    write("show version");
    press("Enter");
    expect(field().value).toBe("show version");
    expect(cmd.history).toEqual([]);
  });

  test("Escape closes the bar and keeps what was written", () => {
    show();
    write("half a line");
    const event = press("Escape");
    expect(event.defaultPrevented).toBe(true);
    expect(closed).toBe(1);
    expect(cmd.text).toBe("half a line");
  });

  test("Enter in the middle of an input method's composition sends nothing", () => {
    show();
    write("ni");
    press("Enter", { isComposing: true });
    expect(sent).toEqual([]);
  });
});

describe("history", () => {
  function send(text: string) {
    write(text);
    press("Enter");
  }

  test("Up and Down walk what was sent, and Down returns to the draft", () => {
    show();
    send("show version");
    send("show clock");
    write("half");
    press("ArrowUp");
    expect(field().value).toBe("show clock");
    press("ArrowUp");
    expect(field().value).toBe("show version");
    // At the oldest: it stays.
    press("ArrowUp");
    expect(field().value).toBe("show version");
    press("ArrowDown");
    expect(field().value).toBe("show clock");
    press("ArrowDown");
    expect(field().value).toBe("half");
  });

  test("a recalled line is sent only on Enter", () => {
    show();
    send("show version");
    press("ArrowUp");
    expect(sent).toHaveLength(1);
    press("Enter");
    expect(sent.map((each) => each.text)).toEqual([
      "show version\n",
      "show version\n",
    ]);
    // The same line twice in a row is kept once.
    expect(cmd.history).toEqual(["show version"]);
  });

  test("in a text of several lines Up moves the caret until the first line", () => {
    show();
    send("old");
    write("one\ntwo");
    field().setSelectionRange(7, 7);
    // On the second line: the caret's, not the history's.
    const move = press("ArrowUp");
    expect(move.defaultPrevented).toBe(false);
    expect(field().value).toBe("one\ntwo");
    field().setSelectionRange(1, 1);
    const recall = press("ArrowUp");
    expect(recall.defaultPrevented).toBe(true);
    expect(field().value).toBe("old");
  });

  test("it is kept while the bar is closed and remounted", () => {
    show();
    send("show version");
    unmount(component!);
    component = null;
    show();
    press("ArrowUp");
    expect(field().value).toBe("show version");
  });

  test("it holds the last hundred", () => {
    show();
    for (let n = 0; n < HISTORY_LIMIT + 5; n++) send(`line ${n}`);
    expect(cmd.history).toHaveLength(HISTORY_LIMIT);
    expect(cmd.history[0]).toBe("line 5");
  });
});

describe("commandText", () => {
  test("ends in one line break, whatever the field held", () => {
    expect(commandText("show version")).toBe("show version\n");
    expect(commandText("a\r\nb")).toBe("a\nb\n");
    expect(commandText("a\n")).toBe("a\n");
    expect(commandText("")).toBe("\n");
  });
});
