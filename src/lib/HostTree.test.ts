// The Hosts view's tree with thousands of hosts (#146): only the rows on
// screen are in the page, scrolling and selecting bring the right ones in,
// words typed while the core matches earlier ones wait for it, and
// clearing the filter puts the folders back as they were.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import HostTreeHost from "../test/HostTreeHost.svelte";
import { fakeShell, pending, type FakeShell } from "../test/shell";
import { inventory, setWorkspace } from "./inventory.svelte";
import { VIRTUAL_FROM } from "./treeRows";
import type { Folder, Host } from "./workspace";

const SETTINGS = {} as Folder["settings"];

function host(path: string, name: string): Host {
  return {
    id: `${path}/${name}.yaml`,
    name,
    address: "10.0.0.1",
    vendor: null,
    model: null,
    serial_number: null,
    site: null,
    building: null,
    room: null,
    rack: null,
    rack_unit: null,
    role: null,
    description: null,
    tags: [],
    custom: [],
    settings: SETTINGS,
  };
}

/** `folders` folders `site-NNN` at the top, `each` hosts `hNNNNN` in each. */
function tree(folders: number, each: number): Folder {
  const children: Folder[] = [];
  let n = 0;
  for (let f = 1; f <= folders; f++) {
    const path = `site-${String(f).padStart(3, "0")}`;
    const hosts: Host[] = [];
    for (let i = 0; i < each; i++) {
      hosts.push(host(path, `h${String(++n).padStart(5, "0")}`));
    }
    children.push({
      name: path,
      path,
      description: null,
      tags: [],
      settings: SETTINGS,
      folders: [],
      hosts,
    });
  }
  return {
    name: "ws",
    path: "",
    description: null,
    tags: [],
    settings: SETTINGS,
    folders: children,
    hosts: [],
  };
}

const ROW = 28;
let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  setWorkspace(null);
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  setWorkspace(null);
  document.body.innerHTML = "";
});

function show(folder: Folder, height = 20 * ROW) {
  component = mount(HostTreeHost, {
    target: document.body,
    props: { tree: folder, height },
  });
  flushSync();
}

const scroller = () =>
  document.querySelector<HTMLElement>("[data-test-scroller]")!;
const drawnHosts = () =>
  [...document.querySelectorAll<HTMLElement>("[data-host]")].map(
    (row) => row.dataset.host,
  );
const rowsInPage = () => document.querySelectorAll("[data-item]").length;

function openAll(folder: Folder) {
  for (const child of folder.folders) inventory.expanded[child.path] = true;
  flushSync();
}

function scrollTo(top: number) {
  scroller().scrollTop = top;
  scroller().dispatchEvent(new Event("scroll"));
  flushSync();
}

/** Lets the answers already given reach the page. */
const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await new Promise((done) => setTimeout(done, 0));
  flushSync();
};

describe("a large tree", () => {
  test("puts only the rows on screen in the page, standing in for the rest", () => {
    const big = tree(100, 50);
    show(big);
    openAll(big);
    const list = document.querySelector<HTMLElement>("[data-tree-rows]")!;
    expect(list.dataset.treeRows).toBe("5100");
    expect(list.dataset.treeVirtual).toBeDefined();
    // A screen of 20 rows and a few beyond it, not 5,100.
    expect(rowsInPage()).toBeLessThan(60);
    expect(drawnHosts()[0]).toBe("site-001/h00001.yaml");
    // The space of the rows not drawn keeps the scroll bar true.
    const below = parseFloat(list.style.paddingBottom);
    expect(below + rowsInPage() * ROW).toBe(5100 * ROW);
  });

  test("draws the rows of the place scrolled to", () => {
    const big = tree(100, 50);
    show(big);
    openAll(big);
    // Row 2,551 from the top is site-051's own row (51 rows per folder).
    scrollTo(2550 * ROW);
    const folder = document.querySelector('[data-path="site-051"]');
    expect(folder).not.toBeNull();
    expect(drawnHosts()).toContain("site-051/h02501.yaml");
    expect(drawnHosts()).not.toContain("site-001/h00001.yaml");
    expect(rowsInPage()).toBeLessThan(60);
    // Each row drawn says its place among all 5,100.
    const item = folder!.closest("li")!;
    expect(item.getAttribute("aria-posinset")).toBe("2551");
    expect(item.getAttribute("aria-setsize")).toBe("5100");
  });

  test("scrolls a host selected far below into the page", () => {
    const big = tree(100, 50);
    show(big);
    openAll(big);
    expect(drawnHosts()).not.toContain("site-090/h04480.yaml");
    inventory.selected = { kind: "host", id: "site-090/h04480.yaml" };
    flushSync();
    expect(scroller().scrollTop).toBeGreaterThan(4000 * ROW);
    const row = document.querySelector('[data-host="site-090/h04480.yaml"]');
    expect(row?.getAttribute("aria-pressed")).toBe("true");
  });

  test("a small tree keeps every row in the page", () => {
    const small = tree(5, 10);
    show(small);
    openAll(small);
    expect(55).toBeLessThan(VIRTUAL_FROM);
    expect(rowsInPage()).toBe(55);
    const list = document.querySelector<HTMLElement>("[data-tree-rows]")!;
    expect(list.dataset.treeVirtual).toBeUndefined();
    // Folders first, each followed by its open rows, then hosts; a host's
    // row drops into its folder.
    const first = document.querySelectorAll<HTMLElement>("[data-item]");
    expect(first[0].dataset.path).toBe("site-001");
    expect(first[1].dataset.host).toBe("site-001/h00001.yaml");
    expect(first[1].dataset.drop).toBe("site-001");
    expect(first[11].dataset.path).toBe("site-002");
  });

  test("a selection of several marks its rows", () => {
    const big = tree(100, 50);
    show(big);
    openAll(big);
    inventory.several = ["site-001/h00002.yaml", "site-001/h00004.yaml"];
    flushSync();
    const pressed = [
      ...document.querySelectorAll<HTMLElement>("[aria-pressed=true]"),
    ].map((row) => row.dataset.host);
    expect(pressed).toEqual(["site-001/h00002.yaml", "site-001/h00004.yaml"]);
  });
});

describe("the filter", () => {
  function answerFilter(folders: string[], hosts: string[]) {
    shell.answer("filter_apply", () => ({ folders, hosts }));
  }

  const typed = (call: { args: Record<string, unknown> }) =>
    (call.args.filter as { conditions: { value: string }[] }).conditions[0]
      .value;

  test("asks the core at once for words typed while it is not matching", async () => {
    answerFilter([], []);
    show(tree(3, 3));
    inventory.query = "h0";
    flushSync();
    expect(shell.called("filter_apply").map(typed)).toEqual(["h0"]);
    await settle();
    inventory.query = "h00";
    flushSync();
    expect(shell.called("filter_apply").map(typed)).toEqual(["h0", "h00"]);
  });

  test("words typed while the core matches wait for it, only the last asked", async () => {
    const answers: ReturnType<typeof pending<unknown>>[] = [];
    shell.answer("filter_apply", () => {
      const answer = pending<unknown>();
      answers.push(answer);
      return answer.promise;
    });
    show(tree(3, 3));
    for (const words of ["h", "h0", "h00", "h000"]) {
      inventory.query = words;
      flushSync();
    }
    expect(shell.called("filter_apply").map(typed)).toEqual(["h"]);
    answers[0].resolve({ folders: [], hosts: [] });
    await settle();
    expect(shell.called("filter_apply").map(typed)).toEqual(["h", "h000"]);
    answers[1].resolve({
      folders: ["site-001"],
      hosts: ["site-001/h00001.yaml"],
    });
    await settle();
    expect(drawnHosts()).toEqual(["site-001/h00001.yaml"]);
  });

  test("cleared, puts back the folders open before it", async () => {
    const small = tree(4, 2);
    show(small);
    inventory.expanded["site-001"] = true;
    flushSync();
    answerFilter(["site-003", "site-004"], ["site-003/h00005.yaml"]);
    inventory.query = "h00005";
    flushSync();
    await settle();
    expect(inventory.expanded["site-003"]).toBe(true);
    // Closed while the filter shows.
    inventory.expanded["site-001"] = false;

    inventory.query = "";
    flushSync();
    expect({ ...inventory.expanded }).toEqual({ "site-001": true });
    expect(drawnHosts()).toEqual([
      "site-001/h00001.yaml",
      "site-001/h00002.yaml",
    ]);
  });

  test("cleared, keeps the host selected meanwhile in view", async () => {
    const small = tree(4, 2);
    show(small);
    answerFilter(["site-004"], ["site-004/h00008.yaml"]);
    inventory.query = "h00008";
    flushSync();
    await settle();
    inventory.selected = { kind: "host", id: "site-004/h00008.yaml" };
    inventory.query = "";
    flushSync();
    expect({ ...inventory.expanded }).toEqual({ "site-004": true });
    expect(drawnHosts()).toContain("site-004/h00008.yaml");
  });
});
