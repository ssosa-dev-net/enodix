// The host editor while a git pull changes the host's file (#521): Save
// keeps what the pull brought, entry by entry in the lists, and asks where
// both changed the same one.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import HostEditor from "./HostEditor.svelte";
import {
  edit,
  question as unsavedQuestion,
  revertAll,
  settleUnsaved,
  shown,
  unsaved,
} from "./hostDrafts.svelte";
import { inventory } from "./inventory.svelte";
import { lostComments } from "./lostComments.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";
import { findHost, type Host, type Settings } from "./workspace";

const ID = "r1.yaml";
const R1 = {
  id: ID,
  name: "r1",
  address: "10.0.0.1",
  site: null,
  description: null,
  tags: ["core"],
  custom: [
    { key: "asn", value: "65001" },
    { key: "loopback", value: "10.255.0.1" },
  ],
  settings: { web_links: [], forwards: [], buttons: [], serial: {} },
} as unknown as Host;

let shell: FakeShell;
let component: ReturnType<typeof mount>;
let revision = 1;

function holding(host: Host) {
  const view = workspaceView("/ws", [host], ++revision);
  view.tree.settings = {} as Settings;
  return view;
}
/** The workspace is read again after a pull made `changes`. */
async function pull(changes: Partial<Host>) {
  inventory.workspace = holding({ ...R1, ...changes });
  await settle();
}
const saved = () => findHost(inventory.workspace!.tree, ID)!;
async function change(changes: (host: Host) => Partial<Host>) {
  edit(saved(), changes);
  await settle();
}
const sent = () =>
  shell.called("host_save").map(({ args }) => args.host as Host);
const customOf = (host: Host) =>
  Object.fromEntries(host.custom.map(({ key, value }) => [key, value]));
const setCustom = (key: string, value: string) => (host: Host) => ({
  custom: host.custom.map((field) =>
    field.key === key ? { key, value } : field,
  ),
});
async function click(selector: string) {
  document.querySelector<HTMLElement>(selector)!.click();
  await settle();
}
const question = () => document.querySelector("[data-changed-on-disk]");

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("host_save", ({ host }) => ({
    workspace: holding(host as Host),
    result: null,
  }));
  inventory.workspace = holding(R1);
  component = mount(HostEditor, {
    target: document.body,
    props: { subject: ID, onconnect: () => {}, onclose: () => {} },
  });
  await settle();
});

afterEach(() => {
  void unmount(component);
  revertAll();
  inventory.workspace = null;
});

test("Save keeps what the pull brought to the lists the user edited", async () => {
  await change((host) => ({
    ...setCustom("loopback", "10.255.0.9")(host),
    tags: [...host.tags, "edited-here"],
  }));
  await pull({
    site: "Madrid",
    tags: ["core", "from-the-pull"],
    custom: [
      { key: "asn", value: "65100" },
      { key: "loopback", value: "10.255.0.1" },
      { key: "circuit", value: "MAD-7" },
    ],
  });
  // The form shows it before the save.
  expect(
    document.querySelector<HTMLInputElement>("[data-custom=asn]")?.value,
  ).toBe("65100");
  expect(question()).toBeNull();

  await click("[data-host-save]");
  const [host] = sent();
  expect(host.site).toBe("Madrid");
  expect(host.tags).toEqual(["core", "from-the-pull", "edited-here"]);
  expect(customOf(host)).toEqual({
    asn: "65100",
    circuit: "MAD-7",
    loopback: "10.255.0.9",
  });
  expect(unsaved(ID)).toBe(0);
});

test("an entry both changed is asked about, and nothing is saved until then", async () => {
  await change(setCustom("asn", "65009"));
  await pull({ custom: [{ key: "asn", value: "65100" }] });
  expect(question()?.textContent).toContain("Custom field asn");
  expect(question()?.textContent).toContain("65009");
  expect(question()?.textContent).toContain("65100");

  await click("[data-host-save]");
  expect(sent()).toEqual([]);
  expect(
    document.querySelector("[data-host-save-error]")?.textContent,
  ).toContain("Custom field asn");

  await click("[data-changed-keep=mine]");
  expect(question()).toBeNull();
  await click("[data-host-save]");
  // The other field the pull took out stays out.
  expect(customOf(sent()[0])).toEqual({ asn: "65009" });
  expect(unsaved(ID)).toBe(0);
});

test("a save refused for such an entry says nothing once another pull settles it", async () => {
  await change(setCustom("asn", "65009"));
  await pull({ custom: [{ key: "asn", value: "65100" }] });
  await click("[data-host-save]");
  await pull({ custom: [{ key: "asn", value: "65001" }] });
  expect(question()).toBeNull();
  expect(document.querySelector("[data-host-save-error]")).toBeNull();
  await click("[data-host-save]");
  expect(customOf(sent()[0])).toEqual({ asn: "65009" });
});

test("a save says which version of the host it was made from", async () => {
  await change(() => ({ address: "10.0.0.2" }));
  await pull({ site: "Madrid" });
  await click("[data-host-save]");
  expect(shell.called("host_save")[0].args).toMatchObject({
    shown: { address: "10.0.0.1", site: "Madrid" },
    host: { address: "10.0.0.2", site: "Madrid" },
  });
});

test("taking theirs leaves the other edits", async () => {
  await change((host) => ({
    ...setCustom("asn", "65009")(host),
    address: "10.0.0.2",
  }));
  await pull({ address: "10.0.0.3", custom: [{ key: "asn", value: "65100" }] });
  await click("[data-changed-entry='custom:asn'] [data-changed-keep=theirs]");
  expect(question()?.textContent).not.toContain("asn");
  await click("[data-changed-entry=address] [data-changed-keep=mine]");
  await click("[data-host-save]");
  expect(sent()[0].address).toBe("10.0.0.2");
  expect(customOf(sent()[0])).toEqual({ asn: "65100" });
});

test("an edit after the pull goes on from what it brought", async () => {
  await change((host) => ({ tags: [...host.tags, "one"] }));
  await pull({ tags: ["core", "pulled"] });
  await change((host) => ({ tags: [...host.tags, "two"] }));
  await pull({ tags: ["core"] });
  expect(shown(saved()).tags).toEqual(["core", "one", "two"]);
});

test("edits made while a save is on its way stay unsaved, on top of it", async () => {
  await change(setCustom("asn", "65009"));
  let arrive!: () => void;
  const arrived = new Promise<void>((resolve) => (arrive = resolve));
  shell.answer("host_save", async ({ host }) => {
    await arrived;
    return { workspace: holding(host as Host), result: null };
  });
  await click("[data-host-save]");
  await change(setCustom("loopback", "10.255.0.9"));
  arrive();
  await settle();
  expect(unsaved(ID)).toBe(1);
  expect(question()).toBeNull();
  expect(customOf(shown(saved()))).toEqual({
    asn: "65009",
    loopback: "10.255.0.9",
  });
});

test("closing the tab with such an entry says that a choice is needed", async () => {
  await change(setCustom("asn", "65009"));
  await pull({ custom: [{ key: "asn", value: "65100" }] });
  const go = settleUnsaved([ID], "closing the tab");
  unsavedQuestion.current!.answer("save");
  await vi.waitFor(() =>
    expect(unsavedQuestion.current?.error).toContain("Custom field asn"),
  );
  unsavedQuestion.current!.answer("cancel");
  expect(await go).toBe(false);
  expect(sent()).toEqual([]);
});

test("a save that keeps the comments says once that nothing was saved", async () => {
  const lost = [{ file: ID, comments: ["# the lab's own router"] }];
  shell.answer("host_save", () => {
    throw { losesComments: lost, askedAt: { root: "/ws", revision } };
  });
  await change(() => ({ site: "Madrid" }));

  document.querySelector<HTMLElement>("[data-host-save]")!.click();
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());
  lostComments.current!.answer(false);
  await settle();

  expect(document.querySelector("[data-host-save-error]")?.textContent).toBe(
    "Nothing was saved: the change would remove a comment from r1.yaml.",
  );
  expect(unsaved(ID)).toBe(1);
});
