// Port forwards in the host editor (#126): the workspace's are added,
// changed and removed as settings (inherited ones shown as such, turned
// off here with `off`), each checked by the core first; a host also lists
// the user's own, kept on this computer, saved at once and marked as
// theirs. What the core refuses is shown as it says it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import ForwardsSetting from "./ForwardsSetting.svelte";
import type { Item } from "./inventory.svelte";
import type {
  EffectiveSettings,
  ForwardSetting,
  OwnForward,
  Settings,
} from "./workspace";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

const host: Item = { kind: "host", id: "Site/r1.yaml" };

/** What `onchange` was asked to save, latest last. */
let saved: Settings[] = [];

async function start(
  own: ForwardSetting[],
  applied: EffectiveSettings["forwards"],
  options: {
    item?: Item;
    mine?: OwnForward[];
    answer?: (shell: FakeShell) => void;
  } = {},
): Promise<FakeShell> {
  document.body.innerHTML = "";
  saved = [];
  const shell = fakeShell();
  shell.answer("own_forwards_list", () => options.mine ?? []);
  options.answer?.(shell);
  const settings = { forwards: own } as Settings;
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(ForwardsSetting, {
    target,
    props: {
      item: options.item ?? host,
      settings,
      effective: { forwards: applied } as EffectiveSettings,
      onchange: async (change: (current: Settings) => Settings) => {
        saved.push(change(settings));
      },
    },
  });
  flushSync();
  await settle();
  return shell;
}

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";

async function fill(name: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

async function submit(selector: string) {
  document
    .querySelector<HTMLFormElement>(selector)!
    .dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  flushSync();
  await settle();
}

async function click(selector: string) {
  document.querySelector<HTMLButtonElement>(selector)!.click();
  flushSync();
  await settle();
}

const gui = { name: "gui", forward: "L 8443:10.0.0.1:443" };
const proxy = { name: "proxy", forward: "D 1080" };

test("the host's forwards are edited, the inherited one shown as such", async () => {
  await start(
    [gui],
    [
      { value: proxy, origin: { kind: "folder", path: "Site" } },
      { value: gui, origin: { kind: "host" } },
    ],
  );
  expect(text("[data-forward=proxy]")).toContain("from Site");
  expect(
    document.querySelector("[data-forward=proxy] [data-forward-input]"),
  ).toBeNull();
  const input = document.querySelector<HTMLInputElement>(
    "[data-forward-input=gui]",
  )!;
  expect(input.value).toBe("L 8443:10.0.0.1:443");

  input.value = "L 9443:10.0.0.1:443";
  input.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  expect(saved.at(-1)!.forwards).toEqual([
    { name: "gui", forward: "L 9443:10.0.0.1:443" },
  ]);

  await click("[data-forward-turn-off=proxy]");
  expect(saved.at(-1)!.forwards).toEqual([
    gui,
    { name: "proxy", forward: "off" },
  ]);

  await click("[data-forward-remove=gui]");
  expect(saved.at(-1)!.forwards).toEqual([]);
});

test("a forward is added once the core takes it, and its refusal is shown", async () => {
  const shell = await start([], [], {
    answer: (shell) =>
      shell.answer("forward_check", (args) =>
        String(args.forward).includes("*")
          ? "forward `web`: `D *:1080` would listen on every address (`*`)"
          : null,
      ),
  });
  await fill("new-forward-name", "web");
  await fill("new-forward", "D *:1080");
  await submit("[data-forward-form]");
  expect(saved).toEqual([]);
  expect(text("[data-forward-error]")).toContain("would listen on every");
  expect(shell.called("forward_check").at(-1)!.args).toEqual({
    name: "web",
    forward: "D *:1080",
    own: false,
  });

  await fill("new-forward", "D 1080");
  await submit("[data-forward-form]");
  expect(saved.at(-1)!.forwards).toEqual([{ name: "web", forward: "D 1080" }]);
  expect(document.querySelector("[data-forward-error]")).toBeNull();
  expect(
    document.querySelector<HTMLInputElement>('[name="new-forward"]')!.value,
  ).toBe("");
});

test("a forward turned off here can be turned back on", async () => {
  await start(
    [{ name: "proxy", forward: "off" }],
    // Off: the folder's no longer applies.
    [],
  );
  expect(text("[data-forward-off-here=proxy]")).toContain("Off here");
  await click("[data-forward-off-here=proxy] button");
  expect(saved.at(-1)!.forwards).toEqual([]);
});

test("your own forwards are listed as yours, kept at once, and the core's refusal shown", async () => {
  const mine: OwnForward = {
    name: "mine",
    forward: "D 1081",
    address: "10.0.0.1",
    port: 22,
    here: true,
  };
  const shell = await start([gui], [{ value: gui, origin: { kind: "host" } }], {
    mine: [mine, { ...mine, name: "gui", forward: "L 9443:10.0.0.1:443" }],
    answer: (shell) =>
      shell.answer("own_forwards_save", (args) => {
        const forwards = args.forwards as ForwardSetting[];
        if (forwards.some((f) => f.forward === "off"))
          throw "forward `x`: `off` drops a forward set in a folder above";
        return forwards.map((f) => ({ ...mine, ...f }));
      }),
  });
  expect(shell.called("own_forwards_list")[0].args).toEqual({
    id: "Site/r1.yaml",
  });
  expect(text("[data-own-forward=mine]")).toContain("yours");
  // A workspace forward of the same name is replaced by yours.
  expect(
    document.querySelector("[data-forward=gui] [data-forward-replaced]"),
  ).not.toBeNull();

  await fill("new-own-forward-name", "x");
  await fill("new-own-forward", "off");
  await submit("[data-own-forward-form]");
  expect(text("[data-own-forward-error]")).toContain("`off` drops");
  expect(document.querySelector("[data-own-forward=x]")).toBeNull();

  await fill("new-own-forward", "D 1082");
  await submit("[data-own-forward-form]");
  expect(shell.called("own_forwards_save").at(-1)!.args).toEqual({
    id: "Site/r1.yaml",
    forwards: [
      { name: "mine", forward: "D 1081" },
      { name: "gui", forward: "L 9443:10.0.0.1:443" },
      { name: "x", forward: "D 1082" },
    ],
  });
  expect(document.querySelector("[data-own-forward=x]")).not.toBeNull();
  expect(document.querySelector("[data-own-forward-error]")).toBeNull();
  // Never through the workspace's settings.
  expect(saved).toEqual([]);

  await click("[data-own-forward-remove=mine]");
  expect(
    (shell.called("own_forwards_save").at(-1)!.args.forwards as unknown[])
      .length,
  ).toBe(2);
  expect(document.querySelector("[data-own-forward=mine]")).toBeNull();
});

test("your forward kept for another address says it asks, until kept again", async () => {
  const shell = await start([], [], {
    mine: [
      {
        name: "mine",
        forward: "D 1081",
        address: "10.0.0.1",
        port: 22,
        here: false,
      },
    ],
    answer: (shell) =>
      shell.answer("own_forwards_save", (args) =>
        (args.forwards as ForwardSetting[]).map((f) => ({
          ...f,
          address: "10.0.0.2",
          port: 22,
          here: true,
        })),
      ),
  });
  expect(text("[data-own-forward-elsewhere]")).toContain("10.0.0.1:22");
  expect(text("[data-own-forward-elsewhere]")).toContain("asks first");
  await click("[data-own-forward-keep=mine]");
  expect(shell.called("own_forwards_save")).toHaveLength(1);
  expect(document.querySelector("[data-own-forward-elsewhere]")).toBeNull();
});

test("a folder has no forwards of the user's own", async () => {
  const shell = await start([], [], {
    item: { kind: "folder", path: "Site" },
  });
  expect(document.querySelector("[data-forwards-setting]")).not.toBeNull();
  expect(document.querySelector("[data-own-forwards]")).toBeNull();
  expect(shell.called("own_forwards_list")).toHaveLength(0);
});
