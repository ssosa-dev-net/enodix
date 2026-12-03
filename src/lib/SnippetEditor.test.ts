// The snippet editor's steps (#162): written here, checked by the core as
// they are typed, refused on save while a problem remains, and counted
// among the unsaved changes.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import SnippetEditor from "./SnippetEditor.svelte";
import { inventory } from "./inventory.svelte";
import { addRecorded, recordedOf } from "./recordedSnippets";
import { snippetsWithUnsaved } from "./snippetDrafts.svelte";
import type { StepProblem } from "./steps";
import type { WorkspaceView } from "./workspace";
import { fakeShell, type FakeShell } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

const SNIPPET = {
  name: "Save",
  group: null,
  text: "",
  steps: {
    steps: [
      {
        send: "copy running-config startup-config",
        wait: { kind: "prompt" },
        timeoutSecs: null,
        condition: null,
        capture: [],
      },
    ],
    answers: [],
    stops: [],
    timeoutSecs: 30,
  },
};

/** What the core finds wrong: a line the test says is bad, by its text. */
function core(bad: string, field: (at: number) => StepProblem["field"]) {
  shell.answer("steps_check", (args) => {
    const steps = (args.steps as { steps: { send: string | null }[] }).steps;
    const at = steps.findIndex((step) => step.send === bad);
    return at < 0 ? [] : [{ field: field(at), message: `${bad} is bad` }];
  });
}

beforeEach(() => {
  shell = fakeShell();
  shell.answer("steps_check", () => []);
  inventory.workspace = { snippets: [SNIPPET] } as unknown as WorkspaceView;
  shell.answer("snippet_save", () => ({
    workspace: { root: "r", revision: 1, tree: [], snippets: [] },
    result: null,
  }));
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
  document.body.innerHTML = "";
});

function show(subject: string | null = "Save", tab = 7) {
  component = mount(SnippetEditor, {
    target: document.body,
    props: { tab, subject, onclose: () => {} },
  });
  flushSync();
}

function type(element: Element, value: string) {
  (element as HTMLInputElement).value = value;
  element.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function click(selector: string) {
  document.querySelector<HTMLElement>(selector)!.click();
  flushSync();
}

const sendField = (at: number) =>
  document.querySelector(`[data-step="${at}"] [data-step-field=send]`)!;

const saveButton = () =>
  document.querySelector<HTMLButtonElement>("[data-snippet-save]")!;

describe("the steps of a snippet", () => {
  test("are edited in the tab, not left to the file", () => {
    show();
    expect(document.body.textContent).not.toContain("change them there");
    expect(document.querySelector("[data-steps-editor]")).not.toBeNull();
    expect((sendField(0) as HTMLInputElement).value).toBe(
      "copy running-config startup-config",
    );
  });

  test("can be added, moved and removed", () => {
    show();
    click("[data-step-add]");
    expect(document.querySelectorAll("[data-step]")).toHaveLength(2);
    type(sendField(1), "show clock");
    click('[data-step="1"] [data-step-up]');
    const lines = () =>
      [...document.querySelectorAll("[data-step-field=send]")].map(
        (input) => (input as HTMLInputElement).value,
      );
    expect(lines()).toEqual([
      "show clock",
      "copy running-config startup-config",
    ]);
    click('[data-step="0"] [data-step-remove]');
    expect(lines()).toEqual(["copy running-config startup-config"]);
  });

  test("show the problem the core finds beside the field, and are not saved until it is gone", async () => {
    core("oops", (at) => ({ kind: "send", step: at }));
    show();
    click("[data-step-add]");
    type(sendField(1), "oops");
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-step="1"] [data-step-problem="send:1"]')
          ?.textContent,
      ).toContain("oops is bad"),
    );
    expect(saveButton().disabled).toBe(true);

    // Save is refused from the keyboard too.
    document.querySelector("[data-view=snippet]")!.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "s",
        ctrlKey: true,
        bubbles: true,
      }),
    );
    await vi.waitFor(() =>
      expect(
        document.querySelector("[data-snippet-error]")?.textContent,
      ).toContain("oops is bad"),
    );
    expect(shell.called("snippet_save")).toHaveLength(0);

    type(sendField(1), "show clock");
    await vi.waitFor(() =>
      expect(document.querySelector("[data-step-problem]")).toBeNull(),
    );
    expect(saveButton().disabled).toBe(false);
    click("[data-snippet-save]");
    await vi.waitFor(() =>
      expect(shell.called("snippet_save")).toHaveLength(1),
    );
    const sent = shell.called("snippet_save")[0].args as {
      previous: string;
      snippet: { text: string; steps: { steps: { send: string }[] } };
    };
    expect(sent.previous).toBe("Save");
    expect(sent.snippet.text).toBe("");
    expect(sent.snippet.steps.steps.map((step) => step.send)).toEqual([
      "copy running-config startup-config",
      "show clock",
    ]);
  });

  test("are not saved when the core finds a problem the last check missed", async () => {
    show();
    click("[data-step-add]");
    type(sendField(1), "late");
    await vi.waitFor(() =>
      expect(shell.called("steps_check").length).toBeGreaterThan(1),
    );
    // The core now objects, before the editor has heard of it.
    core("late", (at) => ({ kind: "send", step: at }));
    click("[data-snippet-save]");
    await vi.waitFor(() =>
      expect(
        document.querySelector("[data-snippet-error]")?.textContent,
      ).toContain("late is bad"),
    );
    expect(shell.called("snippet_save")).toHaveLength(0);
  });

  test("count among the unsaved changes", () => {
    show("Save", 9);
    expect(snippetsWithUnsaved()).not.toContain(9);
    click("[data-step-add]");
    expect(snippetsWithUnsaved()).toContain(9);
    expect(
      document
        .querySelector("[data-view=snippet]")
        ?.hasAttribute("data-unsaved"),
    ).toBe(true);
    click('[data-step="1"] [data-step-remove]');
    expect(snippetsWithUnsaved()).not.toContain(9);
  });

  test("keep secrets out: an answer is a line, and a secret is a variable asked for", () => {
    show();
    click("[data-answer-add]");
    expect(
      document.querySelector("[data-steps-editor]")?.textContent,
    ).toContain("Never write a password here");
    expect(document.querySelectorAll("[data-answer]")).toHaveLength(1);
  });

  test("come from the lines of a text snippet when asked", () => {
    inventory.workspace = {
      snippets: [{ name: "Text", group: null, text: "show clock\nshow ntp\n" }],
    } as unknown as WorkspaceView;
    show("Text", 11);
    expect(document.querySelector("[data-steps-editor]")).toBeNull();
    click("[data-snippet-use-steps]");
    const lines = [...document.querySelectorAll("[data-step-field=send]")].map(
      (input) => (input as HTMLInputElement).value,
    );
    expect(lines).toEqual(["show clock", "show ntp"]);
    expect(snippetsWithUnsaved()).toContain(11);
  });

  test("with a step that sends just Enter are saved as they were, even renamed", async () => {
    const steps = {
      ...SNIPPET.steps,
      steps: [
        ...SNIPPET.steps.steps,
        {
          send: "",
          wait: { kind: "for", pattern: "Press RETURN" },
          timeoutSecs: null,
          condition: null,
          capture: [],
        },
      ],
    };
    inventory.workspace = {
      snippets: [{ ...SNIPPET, steps }],
    } as unknown as WorkspaceView;
    show("Save", 12);
    expect(snippetsWithUnsaved()).not.toContain(12);
    const kind = document.querySelector<HTMLSelectElement>(
      '[data-step="1"] [data-step-field=sendKind]',
    )!;
    expect(kind.value).toBe("enter");
    type(document.querySelector("#snippet-name")!, "Save it");
    click("[data-snippet-save]");
    await vi.waitFor(() =>
      expect(shell.called("snippet_save")).toHaveLength(1),
    );
    const sent = shell.called("snippet_save")[0].args as {
      snippet: { steps: unknown };
    };
    expect(sent.snippet.steps).toEqual(steps);
  });

  test("with a check that fails cannot be saved, and say so", async () => {
    shell.answer("steps_check", () => {
      throw new Error("no shell");
    });
    show();
    click("[data-step-add]");
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-step-problem="steps"]')?.textContent,
      ).toContain("could not be checked"),
    );
    expect(saveButton().disabled).toBe(true);
  });
});

// "Record…" on a session (#162): its steps open here as a new snippet.
describe("a recording's steps", () => {
  const RECORDED = {
    steps: [
      {
        send: "show version",
        wait: { kind: "for" as const, pattern: String.raw`/(?m)^r1\#[ \t]*$/` },
        timeoutSecs: null,
        condition: null,
        capture: [],
      },
      {
        send: "enable",
        wait: { kind: "prompt" as const },
        timeoutSecs: null,
        condition: null,
        capture: [],
      },
    ],
    answers: [{ when: "Password:", send: "{{password}}" }],
    stops: [],
    timeoutSecs: 30,
  };

  test("show as a new snippet, unsaved, saved only on Save", async () => {
    const key = addRecorded({ steps: RECORDED, notes: [] });
    show(key, 21);
    expect(document.querySelector("[data-snippet-recorded]")).not.toBeNull();
    expect(document.querySelector("[data-snippet-recorded-notes]")).toBeNull();
    expect((sendField(0) as HTMLInputElement).value).toBe("show version");
    expect((sendField(1) as HTMLInputElement).value).toBe("enable");
    expect(
      document.querySelector<HTMLInputElement>(
        '[data-answer="0"] [data-answer-field=send]',
      )?.value,
    ).toBe("{{password}}");
    expect(
      document
        .querySelector("[data-snippet-editor]")
        ?.getAttribute("data-unsaved"),
    ).not.toBeNull();
    expect(snippetsWithUnsaved()).toContain(21);
    expect(shell.called("snippet_save")).toHaveLength(0);

    type(document.querySelector("#snippet-name")!, "Recorded");
    await vi.waitFor(() => expect(saveButton().disabled).toBe(false));
    click("[data-snippet-save]");
    await vi.waitFor(() =>
      expect(shell.called("snippet_save")).toHaveLength(1),
    );
    const sent = shell.called("snippet_save")[0].args as {
      previous: string | null;
      snippet: { name: string; text: string; steps: unknown };
    };
    expect(sent.previous).toBeNull();
    expect(sent.snippet.name).toBe("Recorded");
    expect(sent.snippet.text).toBe("");
    expect(sent.snippet.steps).toEqual(RECORDED);
    // Saved: no copy is kept beside the workspace.
    expect(recordedOf(key)).toBeNull();
  });

  test("say what was masked or dropped", () => {
    const masked =
      "Step 1: a value after a word such as secret, password, key or community was recorded as {{secret}}, not as typed. Check the line.";
    const key = addRecorded({ steps: RECORDED, notes: [masked] });
    show(key, 24);
    const notes = document.querySelector("[data-snippet-recorded-notes]");
    expect(notes?.textContent).toContain(masked);
  });

  test("closed unsaved are let go", () => {
    const key = addRecorded({ steps: RECORDED, notes: [] });
    show(key, 22);
    if (component) unmount(component);
    component = null;
    expect(recordedOf(key)).toBeNull();
  });

  test("that are gone say so", () => {
    show("recorded:999", 23);
    expect(document.querySelector("[data-snippet-form]")).toBeNull();
    expect(document.body.textContent).toContain("closed without being saved");
  });

  test("never stand for a saved snippet of the same name", () => {
    const key = addRecorded({ steps: RECORDED, notes: [] });
    expect(key).not.toBe("recorded:999");
    show("recorded:999", 25);
    expect(recordedOf(key)).not.toBeNull();
  });
});
