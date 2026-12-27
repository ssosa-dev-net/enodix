// The one menu of the app (#705): its keys, its second list and where the
// keyboard goes as it closes.
import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import Menu, { type MenuEntry } from "./Menu.svelte";

let component: ReturnType<typeof mount> | null = null;
let before: HTMLButtonElement;
const run = vi.fn<(id: string) => void>();
const onclose = vi.fn(() => {
  if (component) unmount(component);
  component = null;
});

const item = (id: string, label: string, more = {}) => ({
  id,
  label,
  run: () => run(id),
  ...more,
});

const entries: MenuEntry[] = [
  item("connect", "Connect"),
  item("files", "Files", { disabled: true, title: "Telnet has none" }),
  {
    id: "more-jobs",
    label: "More jobs",
    entries: [item("script", "Run script…"), item("send", "Send file…")],
  },
  { separator: true },
  item("delete", "Delete…", { danger: true }),
];

beforeEach(async () => {
  before = document.createElement("button");
  document.body.append(before);
  before.focus();
  component = mount(Menu, {
    target: document.body,
    props: { entries, x: 10, y: 10, onclose },
  });
  flushSync();
  await vi.waitFor(() => expect(focused()).toBe("connect"));
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
  vi.clearAllMocks();
});

const focused = () =>
  (document.activeElement as HTMLElement | null)?.dataset.menu ?? null;
const press = (key: string) => {
  document.activeElement!.dispatchEvent(
    new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
  );
  flushSync();
};
const entry = (id: string) =>
  document.querySelector<HTMLButtonElement>(`[data-menu="${id}"]`);

test("the arrows, Home, End and a first letter move through every entry", () => {
  press("ArrowDown");
  // One that cannot be used is reached too: its reason can be read.
  expect(focused()).toBe("files");
  press("End");
  expect(focused()).toBe("delete");
  press("ArrowDown");
  expect(focused()).toBe("connect");
  press("ArrowUp");
  expect(focused()).toBe("delete");
  press("m");
  expect(focused()).toBe("more-jobs");
  press("Home");
  expect(focused()).toBe("connect");
});

test("an entry that cannot be used does nothing", () => {
  entry("files")!.click();
  expect(run).not.toHaveBeenCalled();
  expect(onclose).not.toHaveBeenCalled();
});

test("Right opens the second list with the keys, Left and Escape step back", async () => {
  press("m");
  press("ArrowRight");
  await vi.waitFor(() => expect(focused()).toBe("script"));
  expect(entry("more-jobs")!.getAttribute("aria-expanded")).toBe("true");
  press("ArrowDown");
  expect(focused()).toBe("send");
  press("ArrowLeft");
  expect(focused()).toBe("more-jobs");
  expect(entry("script")).toBeNull();

  press("ArrowRight");
  await vi.waitFor(() => expect(focused()).toBe("script"));
  press("Escape");
  expect(focused()).toBe("more-jobs");
  expect(onclose).not.toHaveBeenCalled();
  press("Escape");
  expect(onclose).toHaveBeenCalledOnce();
  expect(document.activeElement).toBe(before);
});

test("the pointer resting on an entry opens its second list, on another closes it", async () => {
  entry("more-jobs")!.dispatchEvent(new PointerEvent("pointerenter"));
  await vi.waitFor(() => expect(entry("script")).not.toBeNull());
  entry("connect")!.dispatchEvent(new PointerEvent("pointerenter"));
  await vi.waitFor(() => expect(entry("script")).toBeNull());
});

test("choosing closes it and gives the keys back before the action runs", async () => {
  entry("more-jobs")!.click();
  await vi.waitFor(() => expect(entry("send")).not.toBeNull());
  run.mockImplementationOnce(() => {
    expect(document.activeElement).toBe(before);
    expect(onclose).toHaveBeenCalledOnce();
  });
  entry("send")!.click();
  expect(run).toHaveBeenCalledExactlyOnceWith("send");
});

test("a press outside closes it, and the keys go back where they were", async () => {
  document.body.dispatchEvent(
    new PointerEvent("pointerdown", { bubbles: true }),
  );
  expect(onclose).toHaveBeenCalledOnce();
  await tick();
  await vi.waitFor(() => expect(document.activeElement).toBe(before));
});

test("it closes when something else takes the keys, a dialog that comes by itself", async () => {
  const dialog = document.createElement("input");
  document.body.append(dialog);
  dialog.focus();
  expect(onclose).toHaveBeenCalledOnce();
  await tick();
  expect(document.activeElement).toBe(dialog);
});

test("the terminal of the tab it was opened on does not close it", () => {
  const terminal = document.createElement("textarea");
  terminal.className = "xterm-helper-textarea";
  document.body.append(terminal);
  terminal.focus();
  expect(onclose).not.toHaveBeenCalled();
  expect(document.activeElement?.closest("[role=menu]")).not.toBeNull();
});

test("the keys stay in the menu when its second list closes under them", async () => {
  vi.useFakeTimers();
  try {
    press("ArrowDown");
    press("ArrowDown");
    press("ArrowRight");
    await vi.waitFor(() => expect(focused()).toBe("script"));
    document
      .querySelector("[data-menu=connect]")!
      .dispatchEvent(new PointerEvent("pointerenter"));
    vi.advanceTimersByTime(500);
    flushSync();
    expect(focused()).toBe("more-jobs");
  } finally {
    vi.useRealTimers();
  }
});
