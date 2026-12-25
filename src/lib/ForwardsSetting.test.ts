// Port forwards in the host editor (#126): the workspace's are added,
// changed and removed as settings (inherited ones shown as such, turned
// off here with `off`), each checked by the core first; a host also lists
// the user's own, kept on this computer, each for how the host was reached
// when it was added, changed one at a time at once, each change naming
// what was shown. What the core refuses is shown as it says it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import ForwardsSetting from "./ForwardsSetting.svelte";
import type { Item } from "./inventory.svelte";
import type {
  EffectiveSettings,
  ForwardSetting,
  OwnForward,
  OwnTarget,
  Settings,
} from "./workspace";
import { inventory } from "./inventory.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  inventory.workspace = null;
  if (component) unmount(component);
  component = null;
});

const host: Item = { kind: "host", id: "Site/r1.yaml" };

/** How the host is reached now, and elsewhere. */
const here: OwnTarget = { address: "10.0.0.1", port: 22, route: "r1" };
const there: OwnTarget = { address: "10.0.0.2", port: 22, route: "r1" };

/** What `onchange` was asked to save, latest last. */
let saved: Settings[] = [];

async function start(
  own: ForwardSetting[],
  applied: EffectiveSettings["forwards"],
  options: {
    item?: Item;
    mine?: OwnForward[];
    now?: OwnTarget;
    answer?: (shell: FakeShell) => void;
  } = {},
): Promise<FakeShell> {
  document.body.innerHTML = "";
  saved = [];
  const shell = fakeShell();
  inventory.workspace = workspaceView("/ws");
  shell.answer("own_forwards_list", () => ({
    now: options.now ?? here,
    forwards: options.mine ?? [],
  }));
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

test("your own forwards are listed as yours, changed one at a time, and the core's refusal shown", async () => {
  const mine: OwnForward = {
    name: "mine",
    forward: "D 1081",
    // Kept for elsewhere: no change but "keep" moves it.
    target: there,
    here: false,
  };
  const ownGui: OwnForward = {
    name: "gui",
    forward: "L 9443:10.0.0.1:443",
    target: here,
    here: true,
  };
  let kept = [mine, ownGui];
  const answer = () => ({ now: here, forwards: kept });
  const shell = await start([gui], [{ value: gui, origin: { kind: "host" } }], {
    mine: kept,
    answer: (shell) => {
      shell.answer("own_forward_add", (args) => {
        const forward = args.forward as ForwardSetting;
        if (forward.forward === "off")
          throw "forward `x`: `off` drops a forward set in a folder above";
        kept = [
          ...kept,
          { ...forward, target: args.shown as OwnTarget, here: true },
        ];
        return answer();
      });
      shell.answer("own_forward_change", (args) => {
        kept = kept.map((f) =>
          f.name === args.name ? { ...f, forward: args.forward as string } : f,
        );
        return answer();
      });
      shell.answer("own_forward_remove", (args) => {
        kept = kept.filter((f) => f.name !== args.name);
        return answer();
      });
    },
  });
  expect(shell.called("own_forwards_list")[0].args).toEqual({
    workspace: "/ws",
    id: "Site/r1.yaml",
  });
  expect(text("[data-own-forward=gui]")).toContain("yours");
  expect(text("[data-own-forwards]").replace(/\s+/g, " ")).toContain(
    "as when it was added (now 10.0.0.1:22); otherwise it asks",
  );
  // A workspace forward of the same name is replaced by yours.
  expect(
    document.querySelector("[data-forward=gui] [data-forward-replaced]"),
  ).not.toBeNull();

  await fill("new-own-forward-name", "x");
  await fill("new-own-forward", "off");
  await submit("[data-own-forward-form]");
  expect(text("[data-own-forward-error]")).toContain("`off` drops");
  expect(document.querySelector("[data-own-forward=x]")).toBeNull();

  // Added alone, for where the host was shown.
  await fill("new-own-forward", "D 1082");
  await submit("[data-own-forward-form]");
  expect(shell.called("own_forward_add").at(-1)!.args).toEqual({
    workspace: "/ws",
    id: "Site/r1.yaml",
    forward: { name: "x", forward: "D 1082" },
    shown: here,
  });
  expect(document.querySelector("[data-own-forward=x]")).not.toBeNull();
  expect(document.querySelector("[data-own-forward-error]")).toBeNull();
  // The one kept for elsewhere stays so.
  expect(
    document.querySelector(
      "[data-own-forward=mine] [data-own-forward-elsewhere]",
    ),
  ).not.toBeNull();
  // Never through the workspace's settings.
  expect(saved).toEqual([]);

  // Changed alone, naming what it was kept for.
  const input = document.querySelector<HTMLInputElement>(
    "[data-own-forward-input=mine]",
  )!;
  input.value = "D 1090";
  input.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
  await settle();
  expect(shell.called("own_forward_change").at(-1)!.args).toEqual({
    workspace: "/ws",
    id: "Site/r1.yaml",
    name: "mine",
    forward: "D 1090",
    shown: there,
  });

  await click("[data-own-forward-remove=mine]");
  expect(shell.called("own_forward_remove").at(-1)!.args).toEqual({
    workspace: "/ws",
    id: "Site/r1.yaml",
    name: "mine",
  });
  expect(document.querySelector("[data-own-forward=mine]")).toBeNull();
});

test("your forward kept for another address says where the host is now, until kept for it", async () => {
  const mine: OwnForward = {
    name: "mine",
    forward: "D 1081",
    target: here,
    here: false,
  };
  const shell = await start([], [], {
    mine: [mine],
    now: there,
    answer: (shell) =>
      shell.answer("own_forward_keep_here", (args) => ({
        now: there,
        forwards: [{ ...mine, target: args.shown as OwnTarget, here: true }],
      })),
  });
  expect(text("[data-own-forward-elsewhere]")).toContain("10.0.0.1:22");
  expect(text("[data-own-forward-elsewhere]")).toContain("at 10.0.0.2:22 now");
  expect(text("[data-own-forward-elsewhere]")).toContain("asks first");
  expect(text("[data-own-forward-keep=mine]")).toBe("Keep for 10.0.0.2:22");
  await click("[data-own-forward-keep=mine]");
  expect(shell.called("own_forward_keep_here").at(-1)!.args).toEqual({
    workspace: "/ws",
    id: "Site/r1.yaml",
    name: "mine",
    shown: there,
  });
  expect(document.querySelector("[data-own-forward-elsewhere]")).toBeNull();
});

test("your forward kept for the same address reached another way says so", async () => {
  await start([], [], {
    mine: [
      {
        name: "mine",
        forward: "D 1081",
        target: { ...here, route: "before" },
        here: false,
      },
    ],
  });
  expect(text("[data-own-forward-elsewhere]")).toContain("another way");
  expect(text("[data-own-forward-elsewhere]")).toContain("jump hosts");
});

test("a change refused as made on what is no longer so shows why and the forwards as kept", async () => {
  let now = here;
  const shell = await start([], [], {
    answer: (shell) => {
      shell.answer("own_forwards_list", () => ({ now, forwards: [] }));
      shell.answer("own_forward_add", () => {
        now = there;
        throw "the host changed since it was shown: it is at 10.0.0.2:22 now. Nothing was changed; look again";
      });
    },
  });
  await fill("new-own-forward-name", "x");
  await fill("new-own-forward", "D 1082");
  await submit("[data-own-forward-form]");
  expect(text("[data-own-forward-error]")).toContain("look again");
  expect(document.querySelector("[data-own-forward=x]")).toBeNull();
  // Shown again as the core keeps them: where the host is now.
  expect(text("[data-own-forwards-now]")).toContain("10.0.0.2:22");
  expect(shell.called("own_forwards_list")).toHaveLength(2);
});

test("a folder has no forwards of the user's own", async () => {
  const shell = await start([], [], {
    item: { kind: "folder", path: "Site" },
  });
  expect(document.querySelector("[data-forwards-setting]")).not.toBeNull();
  expect(document.querySelector("[data-own-forwards]")).toBeNull();
  expect(shell.called("own_forwards_list")).toHaveLength(0);
});
