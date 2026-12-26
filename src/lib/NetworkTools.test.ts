// The Network tools tab (#685): a ping starts only when asked for, never by
// itself for a host that is reached another way, and ends with its tab; what
// the core answers is shown as it is.

import { flushSync, mount, unmount } from "svelte";
import type { Channel } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test } from "vitest";
import { inventory } from "./inventory.svelte";
import NetworkTools from "./NetworkTools.svelte";
import {
  asked,
  openTool,
  shownMillis,
  type Answer,
  type HostTarget,
  type ProbeEvent,
} from "./probes.svelte";
import { setViewOpener } from "./views";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import { workspaceView } from "../test/workspace";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;
let host: HostTarget;
let runs: Channel<ProbeEvent>[];
let opened: unknown[];

const WARNING = "r1 is reached through the jump host bastion.";

beforeEach(() => {
  shell = fakeShell();
  host = { address: "10.0.0.1", warning: null };
  runs = [];
  opened = [];
  asked.now = null;
  shell.answer("probe_host", () => host);
  shell.answer("probe_start", (args) => {
    runs.push(args.onEvent as Channel<ProbeEvent>);
    return runs.length;
  });
  shell.answer("subnet_describe", () => {
    throw "Type a network.";
  });
  shell.answer("mac_list_date", () => "2026-12-26");
  setViewOpener((view) => opened.push(view));
  inventory.workspace = workspaceView("/ws");
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  inventory.workspace = null;
});

async function show(id: string | null) {
  shown = mount(NetworkTools, { target, props: { host: id } });
  await settle();
}

const find = <T extends HTMLElement>(selector: string) =>
  target.querySelector<T>(selector);
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim();
/** The tools in front. */
const front = () =>
  [...target.querySelectorAll<HTMLElement>("[data-tool]:not([hidden])")].map(
    (tool) => tool.dataset.tool,
  );

function type(name: string, value: string) {
  const field = find<HTMLInputElement>(`[name="${name}"]`)!;
  field.value = value;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

async function press(selector: string) {
  find(selector)!.click();
  await settle();
}

function tell(run: number, ...events: ProbeEvent[]) {
  for (const event of events) runs[run].onmessage(event);
  flushSync();
}

const reply = (millis: number): Answer => ({
  kind: "reply",
  from: "10.0.0.1",
  millis,
  ttl: 64,
});

test("a tab that opens sends nothing until it is asked to", async () => {
  await show("r1");
  expect(front()).toEqual(["ping"]);
  expect(find<HTMLInputElement>("[name=ping-target]")!.value).toBe("10.0.0.1");
  expect(runs).toHaveLength(0);

  await press("[data-probe-start=ping]");
  expect(shell.called("probe_start")[0].args.request).toEqual({
    target: "10.0.0.1",
    family: "any",
    kind: "ping",
    count: 5,
  });
  tell(
    0,
    { kind: "started", address: "10.0.0.1", note: null },
    {
      kind: "ping",
      number: 1,
      answer: reply(1.25),
      tally: {
        sent: 1,
        received: 1,
        lostPercent: 0,
        min: 1.25,
        average: 1.25,
        max: 1.25,
      },
    },
    {
      kind: "ping",
      number: 2,
      answer: { kind: "refused", from: "10.0.0.9", what: "no route" },
      tally: {
        sent: 2,
        received: 1,
        lostPercent: 50,
        min: 1.25,
        average: 1.25,
        max: 1.25,
      },
    },
  );
  expect(text("[data-probe-tally]")).toContain(
    "2 sent, 1 answered, 50% lost. Fastest 1.3 ms",
  );
  expect(text("[data-ping='2']")).toContain("10.0.0.9: no route");
  expect(find("[data-probe-start=ping]")).toBeNull();
  tell(0, { kind: "finished", failed: false, summary: "It is over." });
  expect(text("[data-probe-summary]")).toBe("It is over.");
  expect(find("[data-probe-start=ping]")).not.toBeNull();
});

test("choosing Ping for a host reached straight starts it, once", async () => {
  openTool("ping", "r1");
  expect(opened).toEqual([{ view: "tools", subject: "r1" }]);
  await show("r1");
  expect(runs).toHaveLength(1);
  // Again while it runs: the same one goes on.
  openTool("ping", "r1");
  await settle();
  expect(runs).toHaveLength(1);
  // For another host, or none: not this tab's.
  openTool("trace", "r2");
  openTool("trace");
  await settle();
  expect(front()).toEqual(["ping"]);
  expect(runs).toHaveLength(1);

  openTool("trace", "r1");
  await settle();
  expect(front()).toEqual(["trace"]);
  expect(shell.called("probe_start")[1].args.request).toEqual({
    target: "10.0.0.1",
    family: "any",
    kind: "trace",
  });
});

test("a host reached another way warns, and starts only by its button", async () => {
  host = { address: "10.0.0.1", warning: WARNING };
  openTool("ping", "r1");
  await show("r1");
  expect(runs).toHaveLength(0);
  expect(text("[data-tool=ping] [data-probe-warning]")).toBe(WARNING);
  expect(text("[data-probe-start=ping]")).toBe("Ping anyway");

  await press("[data-probe-start=ping]");
  expect(runs).toHaveLength(1);
  tell(0, { kind: "finished", failed: false, summary: "No answer." });
  expect(text("[data-tool=ping] [data-probe-warning]")).toBe(WARNING);

  // Another address is not the host's: the warning is not about it.
  type("trace-target", "192.0.2.1");
  expect(find("[data-tool=trace] [data-probe-warning]")).toBeNull();
  expect(text("[data-probe-start=trace]")).toBe("Trace");
});

test("a host that changes while it is read is pinged as it is now", async () => {
  // It gets a jump host while the first read is still under way.
  const first = pending<HostTarget>();
  const second = pending<HostTarget>();
  await show("r1");
  const reads = [first, second];
  shell.answer("probe_host", () => reads.shift()!.promise);
  openTool("ping", "r1");
  await settle();
  inventory.workspace = workspaceView("/ws");
  await settle();
  expect(reads).toHaveLength(0);
  first.resolve({ address: "10.0.0.1", warning: null });
  await settle();
  expect(runs).toHaveLength(0);
  second.resolve({ address: "10.0.0.1", warning: WARNING });
  await settle();
  expect(runs).toHaveLength(0);
  expect(text("[data-tool=ping] [data-probe-warning]")).toBe(WARNING);

  // And one that is still reached straight is pinged, once.
  const third = pending<HostTarget>();
  const fourth = pending<HostTarget>();
  reads.push(third, fourth);
  openTool("ping", "r1");
  await settle();
  inventory.workspace = workspaceView("/ws");
  await settle();
  third.resolve({ address: "10.0.0.1", warning: null });
  fourth.resolve({ address: "10.0.0.1", warning: null });
  await settle();
  expect(runs).toHaveLength(1);
});

test("choosing ping for the host ends a run to another address", async () => {
  await show("r1");
  type("ping-target", "192.0.2.1");
  await press("[data-probe-start=ping]");
  openTool("ping", "r1");
  await settle();
  expect(shell.called("probe_stop").map(({ args }) => args.id)).toEqual([1]);
  expect(shell.called("probe_start")[1].args.request).toMatchObject({
    target: "10.0.0.1",
  });

  // Once more: the one to the host goes on.
  openTool("ping", "r1");
  await settle();
  expect(runs).toHaveLength(2);
});

test("a ping ends when it is stopped and when its tab closes", async () => {
  await show(null);
  type("ping-target", "192.0.2.1");
  find<HTMLInputElement>("[name=ping-until-stopped]")!.click();
  flushSync();
  await press("[data-probe-start=ping]");
  expect(shell.called("probe_start")[0].args.request).toMatchObject({
    count: null,
  });
  await press("[data-probe-stop=ping]");
  expect(shell.called("probe_stop").map(({ args }) => args.id)).toEqual([1]);
  tell(0, { kind: "finished", failed: false, summary: "Stopped." });

  // Closed before the shell has said which run it is.
  const late = pending<number>();
  shell.answer("probe_start", () => late.promise);
  await press("[data-probe-start=ping]");
  unmount(shown!);
  shown = null;
  late.resolve(2);
  await settle();
  expect(shell.called("probe_stop").map(({ args }) => args.id)).toEqual([1, 2]);
});

test("a hop shows everyone who answered there, and what did not", async () => {
  await show(null);
  await press("[data-tool-choice=trace]");
  type("trace-target", "192.0.2.1");
  await press("[data-probe-start=trace]");
  const hop = (hop: number, attempt: number, answer: Answer): ProbeEvent => ({
    kind: "hop",
    hop,
    attempt,
    answer,
  });
  tell(
    0,
    { kind: "started", address: "192.0.2.1", note: "Sent as UDP." },
    hop(1, 1, { kind: "passed", from: "10.0.0.1", millis: 0.05 }),
    hop(1, 2, { kind: "passed", from: "10.0.0.2", millis: 12.4 }),
    hop(1, 3, { kind: "silent" }),
    hop(2, 1, { kind: "silent" }),
  );
  const cells = (hop: number) =>
    [...find(`[data-hop="${hop}"]`)!.children].map((cell) =>
      cell.textContent!.replace(/\s+/g, " ").trim(),
    );
  expect(cells(1).slice(2)).toEqual(["<0.1 ms", "12 ms", "*"]);
  expect(
    [...target.querySelectorAll("[data-hop='1'] code")].map(
      (address) => address.textContent,
    ),
  ).toEqual(["10.0.0.1", "10.0.0.2"]);
  expect(cells(2)).toEqual(["2", "No answer", "*", "…", "…"]);
  expect(text("[data-probe=trace]")).toContain("Sent as UDP.");
});

test("what the core refuses is said in its words", async () => {
  await show(null);
  shell.answer("probe_start", () => {
    throw "Type an address or a name first.";
  });
  await press("[data-probe-start=ping]");
  expect(text("[data-probe-summary]")).toBe("Type an address or a name first.");
  expect(find("[data-probe-state=failed]")).not.toBeNull();
});

test("the subnet calculator and the MAC lookup answer as one types", async () => {
  await show(null);
  openTool("subnet");
  await settle();
  expect(front()).toEqual(["subnet"]);
  expect(text("[data-subnet-hint]")).toBe("Type a network.");
  shell.answer("subnet_describe", () => ({
    version: 6,
    address: "2001:db8::",
    cidr: "2001:db8::/32",
    prefix: 32,
    network: "2001:db8::",
    mask: null,
    wildcard: null,
    broadcast: null,
    first: "2001:db8::",
    last: "2001:db8:ffff::",
    usable: "79228162514264337593543950336",
    total: "79228162514264337593543950336",
    purpose: null,
  }));
  type("subnet", "2001:db8::/32");
  await settle();
  expect(text("[data-subnet-row=usable]")).toBe(
    "79,228,162,514,264,337,593,543,950,336",
  );
  expect(find("[data-subnet-row=mask]")).toBeNull();
  expect(shell.called("subnet_split")).toHaveLength(0);
  shell.answer("subnet_split", () => ({
    count: "2",
    networks: [
      { cidr: "a", first: "b", last: "c", broadcast: null },
      { cidr: "d", first: "e", last: "f", broadcast: null },
    ],
    more: false,
  }));
  type("subnet-split", "33");
  await settle();
  expect(shell.called("subnet_split")[0].args).toEqual({
    text: "2001:db8::/32",
    prefix: 33,
  });
  expect(target.querySelectorAll("[data-subnet-part]")).toHaveLength(2);

  await press("[data-tool-choice=mac]");
  expect(text("[data-mac-list-date]")).toContain("of 2026-12-26");
  shell.answer("mac_look_up", () => ({
    listDate: "2026-12-26",
    addresses: [
      {
        colon: "00:00:0c:12:34:56",
        hyphen: "00-00-0C-12-34-56",
        dotted: "0000.0c12.3456",
        vendor: "Cisco Systems, Inc",
        note: null,
      },
      {
        colon: "02:00:00:00:00:01",
        hyphen: "02-00-00-00-00-01",
        dotted: "0200.0000.0001",
        vendor: null,
        note: "Set by software",
      },
    ],
    more: false,
  }));
  type("mac", "0000.0c12.3456 0200.0000.0001");
  await settle();
  expect(text("[data-mac='00:00:0c:12:34:56'] [data-mac-vendor]")).toBe(
    "Cisco Systems, Inc",
  );
  expect(text("[data-mac='02:00:00:00:00:01'] [data-mac-vendor]")).toBe(
    "Not in the list",
  );
});

test("times keep a decimal only while it says something", () => {
  expect([0.02, 0.4, 9.96, 12.4].map(shownMillis)).toEqual([
    "<0.1 ms",
    "0.4 ms",
    "10.0 ms",
    "12 ms",
  ]);
});
