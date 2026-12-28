// The filter editor (#148): the condition its form makes, the form's new
// options in the dialog, and the core's reason for a bad pattern shown in it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { fakeShell, type FakeShell } from "../test/shell";
import Dialog from "./Dialog.svelte";
import { filterCondition } from "./filterEditor";
import { inventory, newFilter, setWorkspace } from "./inventory.svelte";
import type { Folder, WorkspaceView } from "./workspace";

const form = (more: Record<string, string>) => ({
  "filter-name": "Lab",
  field: "vendor",
  match: "glob",
  value: "cisco",
  negate: "false",
  ...more,
});

describe("the condition of the form", () => {
  test("a plain value leaves the options out", () => {
    expect(filterCondition(form({}))).toEqual({
      condition: { field: "vendor", value: "cisco" },
    });
  });

  test("the first line is the value, the others alternatives", () => {
    expect(
      filterCondition(form({ value: " cisco \n\n arista\r\njuniper " })),
    ).toEqual({
      condition: {
        field: "vendor",
        value: "cisco",
        alternatives: ["arista", "juniper"],
      },
    });
  });

  test("not, a regular expression, a prefix and a range", () => {
    expect(
      filterCondition(form({ negate: "true", match: "regex", value: "^a-" })),
    ).toEqual({
      condition: { field: "vendor", value: "^a-", negate: true, kind: "regex" },
    });
    expect(
      filterCondition(
        form({ field: "address", match: "cidr", value: "10.20.0.0/16" }),
      ),
    ).toEqual({
      condition: { field: "address", value: "10.20.0.0/16", kind: "cidr" },
    });
    expect(
      filterCondition(
        form({ field: "address", match: "range", value: "10.0.0.1-10.0.0.9" }),
      ),
    ).toEqual({
      condition: {
        field: "address",
        value: "10.0.0.1-10.0.0.9",
        kind: "range",
      },
    });
  });

  test("refuses what is plainly incomplete, saying why", () => {
    expect(filterCondition(form({ value: " \n " }))).toEqual({
      error: "Enter a value to compare with.",
    });
    expect(filterCondition(form({ "filter-name": " " }))).toEqual({
      error: "Give the filter a name.",
    });
    expect(
      filterCondition(form({ match: "cidr", value: "10.0.0.0/8" })),
    ).toMatchObject({
      error: expect.stringContaining("management address"),
    });
    expect(
      filterCondition(form({ field: "text", match: "regex" })),
    ).toMatchObject({
      error: expect.stringContaining("words"),
    });
  });
});

describe("the dialog", () => {
  let shell: FakeShell;
  let component: ReturnType<typeof mount> | null = null;

  beforeEach(() => {
    shell = fakeShell();
    setWorkspace(null);
    inventory.workspace = {
      tree: { hosts: [], folders: [] } as unknown as Folder,
      filters: [],
    } as unknown as WorkspaceView;
  });

  afterEach(() => {
    if (component) unmount(component);
    component = null;
    inventory.dialog = null;
    setWorkspace(null);
    document.body.innerHTML = "";
  });

  function open() {
    newFilter();
    component = mount(Dialog, {
      target: document.body,
      props: { request: inventory.dialog!, onclose: () => {} },
    });
    flushSync();
  }

  function set(name: string, value: string) {
    const control = document.querySelector<HTMLInputElement>(`[name=${name}]`)!;
    control.value = value;
    control.dispatchEvent(
      new Event(name === "value" ? "input" : "change", { bubbles: true }),
    );
    control.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
  }

  const submit = async () => {
    document.querySelector("form")!.requestSubmit();
    for (let i = 0; i < 5; i++) await Promise.resolve();
    await new Promise((done) => setTimeout(done, 0));
    flushSync();
  };

  test("offers not, alternatives and the kinds of match", () => {
    open();
    expect(document.querySelector("[name=negate]")).not.toBeNull();
    expect(document.querySelector("textarea[name=value]")).not.toBeNull();
    const kinds = [...document.querySelectorAll("[name=match] option")].map(
      (option) => option.textContent,
    );
    expect(kinds).toEqual([
      "Equals (* for any text)",
      "Regular expression",
      "Address prefix (CIDR)",
      "Address range (first-last)",
    ]);
  });

  test("saves a negated address range with alternatives", async () => {
    open();
    set("filter-name", "Lab");
    set("field", "address");
    set("match", "range");
    set("value", "10.0.0.10-10.0.0.50\n10.1.0.1-10.1.0.9");
    const tick = document.querySelector<HTMLInputElement>("[name=negate]")!;
    tick.checked = true;
    tick.dispatchEvent(new Event("change", { bubbles: true }));
    await submit();
    expect(shell.called("filter_save").map((call) => call.args.filter)).toEqual(
      [
        {
          name: "Lab",
          conditions: [
            {
              field: "address",
              value: "10.0.0.10-10.0.0.50",
              alternatives: ["10.1.0.1-10.1.0.9"],
              negate: true,
              kind: "range",
            },
          ],
        },
      ],
    );
  });

  test("shows the core's reason for a bad pattern and keeps the dialog", async () => {
    shell.answer("filter_save", () => {
      throw "invalid: `name`: bad regular expression: unclosed group";
    });
    open();
    set("filter-name", "Bad");
    set("field", "name");
    set("match", "regex");
    set("value", "a(b");
    await submit();
    expect(document.querySelector("[role=alert]")?.textContent).toContain(
      "unclosed group",
    );
  });

  test("a filter of that name that changed on disk is replaced by a second Save only (#596)", async () => {
    const conditions = (value: string) => [{ field: "site", value }];
    const LISTED = { name: "Lab", conditions: conditions("Paris") };
    const PULLED = { name: "Lab", conditions: conditions("Madrid") };
    inventory.workspace = { ...inventory.workspace!, filters: [LISTED] };
    shell.answer("filter_save", ({ shown }) => {
      if (JSON.stringify(shown) === JSON.stringify(PULLED))
        return { workspace: inventory.workspace, result: null };
      const why = "the filter Lab was changed outside the app";
      throw { changedOnDisk: { why, now: PULLED } };
    });
    open();
    set("filter-name", "lab");
    set("value", "cisco");
    await submit();
    expect(document.querySelector("[role=alert]")?.textContent).toBe(
      "the filter Lab was changed outside the app. Save again to replace it.",
    );
    await submit();
    expect(document.querySelector("[role=alert]")).toBeNull();
    expect(shell.called("filter_save").map((call) => call.args.shown)).toEqual([
      LISTED,
      PULLED,
    ]);
  });

  test("a plain value or a missing one is checked before asking the core", async () => {
    open();
    set("filter-name", "Lab");
    set("value", "");
    await submit();
    expect(document.querySelector("[role=alert]")?.textContent).toBe(
      "Enter a value to compare with.",
    );
    expect(shell.called("filter_save")).toEqual([]);
  });
});
