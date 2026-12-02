// The button bar (`ButtonBar.svelte`, #107). A click reports the snippet's
// name to the window, which sends it by `sendSnippet`: the function a key
// bound to the snippet, the palette and the Snippets view call, so a text
// snippet goes through `pasteText` and one with steps through the steps'
// own gates. The bar never sends anything itself.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import ButtonBar from "./ButtonBar.svelte";
import { buttonBar } from "./barHidden.svelte";
import type { HostButton } from "./workspace";
import { fakeShell, type FakeShell } from "../test/shell";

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
  shell.answer("snippet_buttons", () => BUTTONS);
  shell.answer("session_buttons", () => BUTTONS);
  buttonBar.set(false);
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  buttonBar.set(false);
  document.body.innerHTML = "";
});

async function show(
  source: ComponentSource,
  sent: string[] = [],
): Promise<string[]> {
  component = mount(ButtonBar, {
    target: document.body,
    props: { source, onsend: (name: string) => void sent.push(name) },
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

describe("hiding the bar", () => {
  test("folds it to a strip, and the strip brings it back", async () => {
    await show({ host: "Europe/r1.yaml" });
    document
      .querySelector<HTMLButtonElement>("[data-button-bar-hide]")!
      .click();
    flushSync();
    expect(document.querySelector("[data-button-bar]")).toBeNull();
    expect(button("Save")).toBeNull();
    expect(buttonBar.hidden).toBe(true);

    document
      .querySelector<HTMLButtonElement>("[data-button-bar-show]")!
      .click();
    flushSync();
    expect(document.querySelector("[data-button-bar]")).not.toBeNull();
    expect(buttonBar.hidden).toBe(false);
  });
});
