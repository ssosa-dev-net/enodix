// A run's output as a table (#712).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import type { CommandTable, RunTables } from "./jobs";
import RunTable from "./RunTable.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let opened: string[];

beforeEach(() => {
  shell = fakeShell();
  opened = [];
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

const table = (over: Partial<CommandTable> = {}): CommandTable => ({
  name: "show version",
  columns: ["model", "serial"],
  rows: [
    { host: "a/sw1.yaml", name: "sw1", cells: ["C9300", ["FOC1", "FOC2"]] },
    { host: "a/sw2.yaml", name: "sw2", cells: ["C9200", ["FOC3"]] },
  ],
  more: 0,
  emptyColumns: [],
  without: [],
  ...over,
});
const tables = (over: Partial<RunTables> = {}): RunTables => ({
  commands: [{ name: "show version", hosts: 2 }],
  untabled: [],
  table: table(),
  unread: [],
  problems: [],
  ...over,
});

async function show(answer: (args: { command: string | null }) => RunTables) {
  shell.answer("job_run_table", (args) =>
    answer(args as { command: string | null }),
  );
  component = mount(RunTable, {
    target: document.body,
    props: {
      workspace: rootAt("/ws"),
      run: "run-1",
      onhost: (host: string) => opened.push(host),
    },
  });
  await settle();
  flushSync();
}
const all = (selector: string) => [
  ...document.querySelectorAll<HTMLElement>(selector),
];
const rows = () =>
  all("[data-table-row]").map((row) =>
    [...row.children].map((cell) => cell.textContent?.trim()).join(" | "),
  );
const click = (selector: string) => {
  document.querySelector<HTMLElement>(selector)!.click();
  flushSync();
};

test("the hosts' answers are rows to sort and filter, and a host opens its text", async () => {
  await show(() => tables());
  expect(rows()).toEqual(["sw1 | C9300 | FOC1, FOC2", "sw2 | C9200 | FOC3"]);

  click("[data-table-sort=model]");
  expect(rows()[0]).toContain("sw2");
  expect(all("th[aria-sort=ascending]")).toHaveLength(1);
  click("[data-table-sort=model]");
  expect(rows()[0]).toContain("sw1");
  expect(all("th[aria-sort=descending]")).toHaveLength(1);

  const filter = document.querySelector<HTMLInputElement>(
    "[name=run-table-filter]",
  )!;
  filter.value = "foc3";
  filter.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
  expect(rows()).toEqual(["sw2 | C9200 | FOC3"]);
  expect(all("[data-table-count]")[0].textContent).toBe("1 of 2 rows");
  click("[data-table-row] button");
  expect(opened).toEqual(["a/sw2.yaml"]);
});

test("another command of the run has its own table", async () => {
  const commands = [
    { name: "show version", hosts: 2 },
    { name: "show clock", hosts: 1 },
  ];
  await show(({ command }) =>
    tables({
      commands,
      table: table(command ? { name: command, columns: [], rows: [] } : {}),
    }),
  );
  const select = document.querySelector<HTMLSelectElement>(
    "[name=run-table-command]",
  )!;
  select.value = "show clock";
  select.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  flushSync();
  expect(all("[data-run-table='show clock']")).toHaveLength(1);
  expect(rows()).toEqual([]);
});

test("a host with no table says why, and what is left out is named", async () => {
  await show(() =>
    tables({
      table: table({
        more: 12,
        emptyColumns: ["config_register"],
        without: [
          { host: "a/sw3.yaml", name: "sw3", reason: "no \u202Eanswer" },
        ],
      }),
      unread: [{ host: "b.yaml", name: "b", reason: "it has no platform" }],
      untabled: [
        {
          typed: "show foo",
          unclear: false,
          hosts: Array.from({ length: 12 }, (_, index) => `srl${index + 1}`),
        },
      ],
      problems: ["_templates/index: line 3"],
    }),
  );
  const without = all("[data-table-without] li").map((li) => li.textContent);
  expect(without[0]).toContain("no \\u{202E}answer");
  expect(without[1]).toContain("it has no platform");
  expect(all("[data-table-cut]")[0].textContent).toContain("12 more rows");
  expect(document.body.textContent).toContain("Config register");
  expect(all("[data-table-untabled]")[0].textContent).toMatch(
    /show foo:\s+srl1, .*, srl10 and 2 more/,
  );
  expect(all("[data-table-problem]")[0].textContent).toContain("line 3");
});

test("a command without a template says so instead of an empty table", async () => {
  await show(() =>
    tables({
      commands: [],
      table: null,
      untabled: [
        { typed: "show foo", unclear: false, hosts: ["a", "b"] },
        { typed: "sh int br", unclear: true, hosts: ["n"] },
      ],
    }),
  );
  expect(all("[data-table-none]")[0].textContent).toContain("show foo");
  expect(all("[data-table-unclear]").length).toBe(1);
  expect(all("[data-table-unclear]")[0].textContent).toContain(
    "sh int br is short for several commands",
  );
  expect(all("[data-table-export]")).toHaveLength(0);
});

test("the CSV file is written where the user says, and only then", async () => {
  await show(() => tables());
  let path: string | null = null;
  shell.answer("plugin:dialog|save", () => path);
  shell.answer("job_run_table_export", () => null);
  click("[data-table-export]");
  await settle();
  expect(shell.called("job_run_table_export")).toHaveLength(0);
  path = "/tmp/table.csv";
  click("[data-table-export]");
  await settle();
  flushSync();
  expect(shell.called("job_run_table_export")).toHaveLength(1);
  expect(all("[data-table-notice]")[0].textContent).toContain(path);
});

test("an answer that fails says why", async () => {
  await show(() => {
    throw "the run is gone";
  });
  expect(all("[data-table-error]")[0].textContent).toBe("the run is gone");
});
