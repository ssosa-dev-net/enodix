// The imports from CSV, an SSH config file and a Nornir inventory, from the
// file to the report (`SessionImport.test.ts` has another tool's sessions).

import { flushSync, mount, unmount, type Component } from "svelte";
import { afterEach, describe, expect, test } from "vitest";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";
import CsvImport from "./CsvImport.svelte";
import { inventory } from "./inventory.svelte";
import { unsavedFormsInTabs } from "./leftBehind.svelte";
import NornirImport from "./NornirImport.svelte";
import SshConfigImport from "./SshConfigImport.svelte";
import type { Folder } from "./workspace";

let shown: ReturnType<typeof mount> | null = null;
let closed = 0;

afterEach(async () => {
  if (shown) await unmount(shown);
  shown = null;
  closed = 0;
  inventory.workspace = null;
  inventory.expanded = {};
});

interface Kind {
  view: Component<{ folder: string; onclose: () => void }>;
  /** Its buttons' and its error's marker. */
  marker: string;
  /** The name of the first step, and of its file field. */
  first: string;
  file: string;
  target: string;
  command: string;
  /** What a layout, a switch or a quit would drop. */
  lost: string;
  /** The rows of its preview under the name it gives them. */
  rows: "rows" | "hosts";
  /** Whether it proposes credential profiles. */
  profiles: boolean;
}

const KINDS: Kind[] = [
  {
    view: CsvImport,
    marker: "csv",
    first: "file",
    file: "csv-file",
    target: "csv-target",
    command: "csv_import",
    lost: "what you chose for the import from CSV",
    rows: "rows",
    profiles: true,
  },
  {
    view: SshConfigImport,
    marker: "ssh-config",
    first: "file",
    file: "ssh-config-file",
    target: "ssh-config-target",
    command: "ssh_config_import",
    lost: "what you chose for the import from an SSH config file",
    rows: "hosts",
    profiles: true,
  },
  {
    view: NornirImport,
    marker: "nornir",
    first: "files",
    file: "nornir-hosts",
    target: "nornir-target",
    command: "nornir_import",
    lost: "what you chose for the import from a Nornir inventory",
    rows: "hosts",
    profiles: false,
  },
];

const row = (line: number, name: string, outcome: object) => ({
  line,
  name,
  host: null,
  file: null,
  username: null,
  login: null,
  note: null,
  outcome,
});

const REPORT = {
  created: [{ line: 1, name: "r1", host: "Madrid/r1.yaml", reason: null }],
  updated: [],
  skipped: [],
  failed: [{ line: 4, name: "r4", host: null, reason: "no address" }],
  createdFolders: [],
  profiles: [],
  files: [],
  reloadError: "the disk is gone",
};

function answers(shell: FakeShell, { command, rows, profiles }: Kind) {
  shell.answer("csv_import_read", () => ({
    separator: "comma",
    headers: ["Name", "User"],
    rows: 4,
    sample: [],
    suggested: [{ kind: "field", field: "name" }, { kind: "username" }],
  }));
  shell.answer(`${command}_preview`, () => ({
    [rows]: [
      row(1, "r1", { kind: "create", id: "Madrid/r1.yaml" }),
      row(2, "r2", { kind: "exists", id: "r2.yaml" }),
      row(3, "r3", { kind: "exists", id: "r3.yaml" }),
      row(4, "r4", { kind: "fail", reason: "no address" }),
    ],
    skipped: [],
    skippedColumns: [],
    included: [],
    newFolders: [],
    folderSettings: [],
    proposedProfiles: profiles
      ? [
          {
            username: "ann",
            suggestedName: "Ann",
            rows: 1,
            login: null,
            problem: null,
            exists: false,
          },
        ]
      : [],
  }));
  shell.answer(`${command}_run`, () => ({
    workspace: inventory.workspace,
    result: REPORT,
  }));
}

const one = <T extends HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);
const step = () => one(".import")!.dataset.step;

async function settled() {
  await settle();
  flushSync();
}

async function type(selector: string, value: string) {
  const field = one<HTMLInputElement>(selector)!;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  field.dispatchEvent(new Event("change", { bubbles: true }));
  await settled();
}

async function press(selector: string) {
  one(selector)!.click();
  await settled();
}

function open({ view }: Kind) {
  const workspace = workspaceView("/ws", [{ id: "r2.yaml" }]);
  const folder = (path: string) =>
    ({ name: path, path, folders: [], hosts: [] }) as unknown as Folder;
  workspace.tree.folders = [folder("Madrid"), folder("Paris")];
  inventory.workspace = workspace;
  const props = reactiveProps({
    folder: "Madrid",
    onclose: () => void closed++,
  });
  shown = mount(view, { target: document.body, props });
  flushSync();
  return props;
}

/** From the file to the preview. */
async function toPreview(kind: Kind) {
  await type(`[name=${kind.file}]`, "/tmp/hosts");
  one<HTMLInputElement>(`[name=${kind.file}]`)!.form!.requestSubmit();
  await settled();
  if (step() === "map") await press("[data-csv=preview]");
}

describe.each(KINDS)("$marker", (kind) => {
  const { marker, command } = kind;

  test("imports the new hosts and the existing ones ticked", async () => {
    const shell = fakeShell();
    answers(shell, kind);
    open(kind);
    expect(document.activeElement).toBe(one(`[name=${kind.file}]`));
    await toPreview(kind);

    expect(step()).toBe("preview");
    expect(document.activeElement).toBe(one("[data-preview-summary]"));
    expect(one("[data-preview-summary]")!.textContent).toContain("1 new, 2 al");
    expect(shell.called(`${command}_preview`).at(-1)!.args.target).toBe(
      "Madrid",
    );
    const go = one<HTMLButtonElement>(`[data-${marker}=import]`)!;
    expect(go.textContent).toMatch(/^Import 1\s+host$/);
    expect(unsavedFormsInTabs()).toEqual([kind.lost]);

    await press("[data-replace-all]");
    expect(go.textContent).toMatch(/^Import 3\s+hosts$/);
    await press("[data-replace='r2.yaml']");
    expect(go.textContent).toMatch(/^Import 2\s+hosts$/);

    go.click();
    flushSync();
    // Being written: nothing is lost any more.
    expect(unsavedFormsInTabs()).toEqual([]);
    expect(go.disabled).toBe(true);
    await settled();
    expect(shell.called(`${command}_run`)[0].args.replace).toEqual(["r3.yaml"]);

    expect(step()).toBe("report");
    expect(inventory.expanded.Madrid).toBe(true);
    expect(document.activeElement).toBe(one("[data-import-report]"));
    expect(one("[data-report=created]")!.dataset.count).toBe("1");
    expect(one("[data-report=failed]")!.textContent).toContain("no address");
    expect(one("[data-report-reload-error]")!.textContent).toContain(
      "the disk is gone",
    );
    await press(`[data-${marker}=close]`);
    expect(closed).toBe(1);
  });

  test("another folder it is opened on is the target, but not of a preview", async () => {
    const shell = fakeShell();
    answers(shell, kind);
    const props = open(kind);
    props.folder = "Paris";
    flushSync();
    await toPreview(kind);
    expect(shell.called(`${command}_preview`).at(-1)!.args.target).toBe(
      "Paris",
    );

    props.folder = "";
    flushSync();
    await press(".actions button:nth-of-type(2)");
    expect(step()).toBe(marker === "csv" ? "map" : kind.first);
    const target = one<HTMLSelectElement>(`[name=${kind.target}]`)!;
    expect(target.value).toBe("Paris");
    expect([...target.options].map(({ text }) => text)).toEqual([
      "ws (top)",
      "Madrid",
      "Paris",
    ]);
    props.folder = "Madrid";
    flushSync();
    expect(target.value).toBe("Madrid");
  });

  test("a refusal is shown until the next try", async () => {
    const shell = fakeShell();
    open(kind);
    answers(shell, kind);
    shell.answer(`${command}_preview`, () => {
      throw "it cannot be read";
    });
    await toPreview(kind);
    expect(one(`[data-${marker}-error]`)!.textContent).toBe(
      "it cannot be read",
    );
    expect(step()).not.toBe("preview");
    answers(shell, kind);
    if (marker === "csv") await press("[data-csv=preview]");
    else await toPreview(kind);
    expect(step()).toBe("preview");
    expect(one(`[data-${marker}-error]`)).toBeNull();
  });
});

test.each(KINDS.filter(({ profiles }) => profiles))(
  "$marker proposes a profile under its user's name, and reads again once it is named",
  async (kind) => {
    const shell = fakeShell();
    answers(shell, kind);
    open(kind);
    await toPreview(kind);
    const named = () =>
      shell
        .called(`${kind.command}_preview`)
        .map(({ args }) =>
          (args.profiles as { name: string }[]).map(({ name }) => name),
        );
    expect(named()).toEqual([[], ["Ann"]]);
    await press("[data-replace-all]");
    await type(`[name=${kind.marker}-profile-0]`, "lab");
    expect(named().at(-1)).toEqual(["lab"]);
    // What was ticked stays.
    expect(one<HTMLInputElement>("[data-replace-all]")!.checked).toBe(true);
  },
);

test("the preview of an inventory says that a host is reached by telnet", async () => {
  const shell = fakeShell();
  const kind = KINDS.find(({ marker }) => marker === "nornir")!;
  answers(shell, kind);
  const host = (protocol: string | null) => ({
    settings: { protocol, port: null },
    fields: [],
    tags: [],
    custom: [],
  });
  const created = (name: string, protocol: string | null) => ({
    ...row(1, name, { kind: "create", id: `${name}.yaml` }),
    host: host(protocol),
  });
  shell.answer("nornir_import_preview", () => ({
    hosts: [created("r1", "telnet"), created("r2", null)],
    skipped: [],
    newFolders: [],
    folderSettings: [],
  }));
  open(kind);
  await toPreview(kind);
  const said = document.body.textContent!;
  expect(said.match(/Protocol: telnet \(not encrypted\)/g)).toHaveLength(1);
});

test("the preview of a Nornir import says what port a new folder gives", async () => {
  const shell = fakeShell();
  const kind = KINDS.find(({ marker }) => marker === "nornir")!;
  answers(shell, kind);
  const created = (name: string, folder: string) => ({
    ...row(1, name, { kind: "create", id: `${folder}/${name}.yaml` }),
    host: {
      folder,
      settings: { protocol: null, port: null },
      fields: [],
      tags: [],
      custom: [],
    },
  });
  shell.answer("nornir_import_preview", () => ({
    hosts: [created("r1", "Lab/Core"), created("r2", "Lab2")],
    skipped: [],
    newFolders: ["Lab", "Lab/Core", "Lab2"],
    folderSettings: [["Lab", { port: 2222, platform: "ios" }]],
  }));
  open(kind);
  await toPreview(kind);
  expect(one("[data-preview-folders]")!.textContent).toContain(
    "Lab (Port: 2222, Platform: ios), Lab/Core, Lab2",
  );
  const row1 = one("[data-preview-host=r1]")!.textContent;
  expect(row1).toContain("Port: 2222 (from Lab)");
  expect(one("[data-preview-host=r2]")!.textContent).not.toContain("Port");
});
