// The neighbour list's tab (#684): what is on which port, that a device the
// workspace may have already is never offered as a new host, and that
// nothing is written but what the plan showed, after a press of Add.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import NeighboursView from "./NeighboursView.svelte";
import { inventory } from "./inventory.svelte";
import { liveJobs } from "./jobs.svelte";
import type { Device, NeighbourList, NewHost } from "./neighbours";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let list: NeighbourList;

const device = (key: string, more: Partial<Device>): Device => ({
  key,
  name: key,
  chassis: null,
  serial: null,
  hardware: null,
  description: null,
  addresses: [],
  capabilities: [],
  platform: null,
  standing: { kind: "missing" },
  ...more,
});
const link = (localPort: string, key: string) => ({
  host: "core1.yaml",
  localPort,
  device: key,
  port: "Ethernet1",
  portDescription: null,
  heard: ["lldp" as const, "cdp" as const],
});

const found = (): NeighbourList => ({
  hosts: [
    {
      id: "core1.yaml",
      name: "core1",
      answered: "2026-12-26T02:00:00Z",
      neighbours: 3,
      notes: ["CDP is not enabled"],
      failed: null,
    },
  ],
  links: [link("Gi1", "leaf1"), link("Gi2", "spine"), link("Gi3", "new1")],
  devices: [
    device("leaf1", {
      standing: {
        kind: "known",
        host: {
          id: "leaf1.yaml",
          name: "leaf1",
          evidence: ["address"],
          against: [],
        },
      },
    }),
    device("spine", {
      standing: {
        kind: "uncertain",
        hosts: [
          {
            id: "spine.yaml",
            name: "spine",
            evidence: ["name"],
            against: ["its address is another one"],
          },
        ],
      },
    }),
    device("new1", {
      name: "new1.lab.example",
      addresses: ["10.0.0.9", "10.0.1.9"],
      platform: "eos",
    }),
  ],
});

beforeEach(() => {
  list = found();
  inventory.workspace = workspaceView("/ws", [
    { id: "core1.yaml", name: "core1" },
  ]);
  shell = fakeShell();
  shell.answer("neighbours_list", () => list);
  shell.answer("neighbours_add_plan", (args) => {
    const devices = args.devices as NewHost[];
    return {
      folder: args.folder,
      credentialProfile: "lab",
      hosts: devices.map((host) => ({
        ...host,
        file: `${host.name}.yaml`,
        problem: host.address ? null : "it has no address: type one",
        warnings: [],
      })),
      digest: JSON.stringify(devices),
    };
  });
  shell.answer("neighbours_add", (args) => ({
    workspace: workspaceView("/ws", [{ id: "core1.yaml" }], 2),
    result: {
      hosts: (args.devices as NewHost[]).map(({ name }) => ({
        name,
        id: `${name}.yaml`,
        error: null,
      })),
      reloadError: null,
    },
  }));
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.workspace = null;
});

async function show() {
  component = mount(NeighboursView, {
    target: document.body.appendChild(document.createElement("div")),
  });
  await shown();
}

async function shown() {
  flushSync();
  await settle();
  flushSync();
}

const one = <T extends HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);

async function click(selector: string) {
  one(selector)!.click();
  await shown();
}

async function type(selector: string, value: string) {
  const field = one<HTMLInputElement>(selector)!;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  await shown();
}

const ports = () =>
  [...document.querySelectorAll<HTMLElement>("[data-neighbour]")].map(
    (row) => row.dataset.port,
  );

test("each port shows its neighbour, and only one that is missing can be chosen", async () => {
  await show();
  expect(ports()).toEqual(["Gi1", "Gi2", "Gi3"]);
  expect(
    [
      ...document.querySelectorAll<HTMLElement>("[data-neighbour-standing]"),
    ].map((cell) => cell.textContent!.replace(/\s+/g, " ").trim()),
  ).toEqual([
    "leaf1",
    "May be spine same name, but its address is another one",
    "No",
  ]);
  expect(
    [...document.querySelectorAll<HTMLElement>("[data-neighbour-tick]")].map(
      (box) => box.dataset.neighbourTick,
    ),
  ).toEqual(["new1"]);
  expect(one("[data-neighbours-remark]")!.textContent).toContain(
    "CDP is not enabled",
  );
  expect(one<HTMLButtonElement>("[data-neighbours=choose]")!.disabled).toBe(
    true,
  );
});

test("the list can be filtered", async () => {
  await show();
  await type("[name=neighbours-query]", "10.0.0.9 gi3");
  expect(ports()).toEqual(["Gi3"]);
  await type("[name=neighbours-query]", "nothing");
  expect(ports()).toEqual([]);
  expect(one("[data-neighbours-none]")).not.toBeNull();
});

test("a chosen neighbour is added as its plan showed, and only then", async () => {
  await show();
  await click("[data-neighbour-tick=new1]");
  await click("[data-neighbours=choose]");
  expect(one<HTMLInputElement>("[name=neighbour-name]")!.value).toBe("new1");
  expect(one<HTMLInputElement>("[name=neighbour-address]")!.value).toBe(
    "10.0.0.9",
  );
  expect(one("[data-neighbour-file]")!.textContent).toBe("new1.yaml");
  expect(one("[data-neighbours-profile]")).not.toBeNull();

  await type("[name=neighbour-address]", "");
  expect(one("[data-neighbour-problem]")!.textContent).toContain("no address");
  expect(one<HTMLButtonElement>("[data-neighbours=add]")!.disabled).toBe(true);

  await type("[name=neighbour-address]", "10.0.1.9");
  await type("[name=neighbour-name]", "access1");
  expect(shell.called("neighbours_add")).toEqual([]);
  await click("[data-neighbours=add]");
  const devices = [{ name: "access1", address: "10.0.1.9", platform: "eos" }];
  expect(shell.called("neighbours_add").map((call) => call.args)).toEqual([
    {
      workspace: "/ws",
      folder: "",
      devices,
      shown: JSON.stringify(devices),
    },
  ]);
  expect(one("[data-neighbours-added]")!.textContent).toContain("access1");
});

test("cancelling writes nothing", async () => {
  await show();
  await click("[data-neighbour-tick=new1]");
  await click("[data-neighbours=choose]");
  await click("[data-neighbours=cancel]");
  expect(one("[data-view=neighbours]")!.dataset.step).toBe("list");
  expect(shell.called("neighbours_add")).toEqual([]);
});

test("the list follows a search that keeps something", async () => {
  list = { hosts: [], links: [], devices: [] };
  await show();
  expect(one("[data-neighbours-empty]")).not.toBeNull();
  list = found();
  liveJobs.neighbours += 1;
  await shown();
  expect(ports()).toHaveLength(3);
});

test("the list is forgotten only after a yes", async () => {
  await show();
  await click("[data-neighbours=clear]");
  expect(shell.called("neighbours_clear")).toEqual([]);
  list = { hosts: [], links: [], devices: [] };
  await click("[data-neighbours=clear-yes]");
  expect(shell.called("neighbours_clear")).toHaveLength(1);
  expect(one("[data-neighbours-empty]")).not.toBeNull();
});

test("a list asked for before the clearing does not come back", async () => {
  await show();
  const late = pending<NeighbourList>();
  shell.answer("neighbours_list", () => late.promise);
  liveJobs.neighbours += 1;
  await settle();
  shell.answer("neighbours_list", () => ({
    hosts: [],
    links: [],
    devices: [],
  }));
  await click("[data-neighbours=clear]");
  await click("[data-neighbours=clear-yes]");
  late.resolve(found());
  await shown();
  expect(one("[data-neighbours-empty]")).not.toBeNull();
});
