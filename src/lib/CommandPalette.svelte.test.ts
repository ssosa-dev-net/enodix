// What the palette finds and lists (#705).
import { flushSync, mount, unmount } from "svelte";
import { beforeEach, expect, test, vi } from "vitest";
import CommandPalette, {
  matchActions,
  type PaletteAction,
} from "./CommandPalette.svelte";
import { inventory } from "./inventory.svelte";
import { hostEntries } from "./itemMenus";
import { itemPaletteActions, sessionPaletteActions } from "./paletteActions";
import { connectedTo, recentHosts } from "./recentHosts";
import type { EffectiveSettings } from "./workspace";
import { fakeShell, settle } from "../test/shell";
import { workspaceView } from "../test/workspace";

const action = (id: string, label: string, words = ""): PaletteAction => ({
  id,
  label,
  words,
  detail: "",
  icon: (() => {}) as unknown as PaletteAction["icon"],
  run: () => {},
});

beforeEach(() => {
  localStorage.clear();
  Element.prototype.scrollIntoView ??= () => {};
});

test("a label that begins with what is typed comes before one that has it", () => {
  const all = [
    action("words", "Highlight rules", "back up"),
    action("inside", "Open Back up view"),
    action("begins", "Back up mad-core-1"),
    action("other", "Ping"),
  ];
  expect(matchActions(all, "back up").map(({ id }) => id)).toEqual([
    "begins",
    "inside",
    "words",
  ]);
  expect(matchActions(all, " ")).toEqual([]);
});

test("a session's actions: the likeliest open the palette, a refused one says why", () => {
  const entry = (id: string, more = {}) => ({
    id,
    label: id,
    run: () => {},
    ...more,
  });
  const listed = sessionPaletteActions(
    [
      entry("hex-view"),
      entry("disconnect"),
      entry("files"),
      entry("open-in-window", { disabled: true, title: "A paste is running" }),
      entry("close-shared-jumps"),
    ],
    "mad-core-1",
  );
  expect(listed.map(({ id }) => id)).toEqual([
    "session-files",
    "session-disconnect",
    "session-hex-view",
    "session-open-in-window",
  ]);
  expect(listed.filter(({ opening }) => opening).length).toBe(2);
  expect(listed[3]).toMatchObject({
    blocked: true,
    detail: "A paste is running",
  });
});

test("the hosts connected to last, each workspace apart, the newest first", () => {
  connectedTo("/a", "r1.yaml");
  connectedTo("/a", "r2.yaml");
  connectedTo("/a", "r1.yaml");
  connectedTo("/b", "r9.yaml");
  connectedTo(null, "r3.yaml");
  expect(recentHosts("/a")).toEqual(["r1.yaml", "r2.yaml"]);
  expect(recentHosts("/b")).toEqual(["r9.yaml"]);
  expect(recentHosts(null)).toEqual([]);
  localStorage.setItem("recent-hosts /a", "broken");
  expect(recentHosts("/a")).toEqual([]);
});

/** The palette over a workspace of three hosts, the last one connected to
 * last, while the core has not answered. */
function openPalette(actions: PaletteAction[] = []) {
  const shell = fakeShell();
  shell.answer("workspace_search", () => new Promise(() => {}));
  inventory.workspace = workspaceView("/ws", [
    { id: "a.yaml" },
    { id: "b.yaml" },
    { id: "c.yaml" },
  ]);
  connectedTo("/ws", "b.yaml");
  connectedTo("/ws", "c.yaml");
  const onconnect = vi.fn();
  const onaddress = vi.fn();
  const props = $state({
    onconnect,
    onaddress,
    onsnippet: () => {},
    target: null,
    actions,
    onclose: () => {},
  });
  const component = mount(CommandPalette, { target: document.body, props });
  flushSync();
  const press = async (key: string) => {
    document
      .querySelector("[name=palette-query]")!
      .dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    await settle();
  };
  return {
    shell,
    onconnect,
    onaddress,
    props,
    press,
    close: () => {
      void unmount(component);
      inventory.workspace = null;
      document.body.innerHTML = "";
    },
  };
}

test("Enter as it opens takes the host connected to last, whatever the core still does", async () => {
  const { onconnect, press, close } = openPalette();
  await press("Enter");
  expect(onconnect).toHaveBeenCalledOnce();
  expect(onconnect.mock.calls[0][0].id).toBe("c.yaml");
  close();
});

test("Enter right after an address opens Quick connect, before the search answers", async () => {
  const { shell, onconnect, onaddress, press, close } = openPalette();
  const field = document.querySelector<HTMLInputElement>(
    "[name=palette-query]",
  )!;
  field.value = "203.0.113.77";
  field.dispatchEvent(new InputEvent("input", { bubbles: true }));
  flushSync();
  shell.answer("workspace_search", () => ({ hits: [], total: 0 }));
  await press("Enter");
  expect(onaddress).toHaveBeenCalledWith("203.0.113.77");
  expect(onconnect).not.toHaveBeenCalled();
  close();
});

test("a chosen action stays chosen when the session's actions change", async () => {
  const ran: string[] = [];
  const entry = (id: string) => ({
    ...action(id, id),
    opening: true,
    run: () => ran.push(id),
  });
  const { props, press, close } = openPalette([
    entry("search"),
    entry("record"),
  ]);
  for (let i = 0; i < 3; i++) await press("ArrowDown");
  props.actions = [entry("reconnect"), entry("search"), entry("record")];
  flushSync();
  await press("Enter");
  expect(ran).toEqual(["record"]);
  close();
});

test("the selected host's menu is in the palette, files only over SSH", () => {
  fakeShell();
  const settings = (protocol: string) =>
    ({
      protocol: { value: protocol, origin: "host" },
      port: null,
      serial: { port: null },
    }) as unknown as EffectiveSettings;
  const listed = (protocol: string) =>
    itemPaletteActions(
      hostEntries({ id: "r1.yaml", name: "r1" }, settings(protocol), {
        connect: () => {},
        logs: true,
      }),
      "r1",
    );
  const ssh = listed("ssh");
  expect(ssh.map(({ label }) => label)).toEqual(
    expect.arrayContaining([
      "Connect by Telnet: r1",
      "Files of r1",
      "Run script for r1",
      "Find neighbours of r1",
      "Move r1…",
      "Delete r1…",
    ]),
  );
  expect(listed("telnet").map(({ id }) => id)).not.toContain("item-files");
});

test("as it opens, the line stays on its host when a pull changes the list", async () => {
  const { onconnect, press, close } = openPalette();
  await press("ArrowDown");
  inventory.workspace = workspaceView("/ws", [
    { id: "a.yaml" },
    { id: "b.yaml" },
  ]);
  flushSync();
  await settle();
  await press("Enter");
  expect(onconnect.mock.calls[0][0].id).toBe("b.yaml");
  close();
});

test("Enter does nothing once the chosen host is gone, until a line is chosen", async () => {
  const onran = vi.fn();
  const { onconnect, press, close } = openPalette([
    { ...action("search", "search"), opening: true, run: onran },
  ]);
  inventory.workspace = workspaceView("/ws", [
    { id: "a.yaml" },
    { id: "b.yaml" },
  ]);
  flushSync();
  await settle();
  await press("Enter");
  expect(onconnect).not.toHaveBeenCalled();
  expect(onran).not.toHaveBeenCalled();
  await press("ArrowDown");
  await press("Enter");
  expect(onconnect.mock.calls[0][0].id).toBe("b.yaml");
  close();
});

test("the chosen host stays chosen when the workspace changes on disk", async () => {
  const { shell, onconnect, press, close } = openPalette();
  const hit = (id: string) => ({ id, name: id, address: "", matches: [] });
  let found = ["a.yaml", "b.yaml", "c.yaml"];
  shell.answer("workspace_search", () => ({
    hits: found.map(hit),
    total: found.length,
  }));
  const field = document.querySelector<HTMLInputElement>(
    "[name=palette-query]",
  )!;
  field.value = "yaml";
  field.dispatchEvent(new InputEvent("input", { bubbles: true }));
  flushSync();
  await settle();
  await press("ArrowDown");
  found = ["0.yaml", "a.yaml", "b.yaml", "c.yaml"];
  inventory.workspace = workspaceView(
    "/ws",
    found.map((id) => ({ id })),
  );
  flushSync();
  await settle();
  await press("Enter");
  expect(onconnect.mock.calls[0][0].id).toBe("b.yaml");
  close();
});
