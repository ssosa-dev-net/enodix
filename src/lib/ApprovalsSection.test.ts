// The Preferences view's list of approvals (#211): every approval kept on
// this computer with what it covers and when it was given; one is taken
// back by what identifies it, all of them only once confirmed; what went
// wrong is said, file by file.

import { dateTimeText } from "./when";
import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ApprovalsSection from "./ApprovalsSection.svelte";
import type { ApprovalList, KeptApproval } from "./approvals.svelte";
import { inventory } from "./inventory.svelte";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let kept: ApprovalList;

const GIVEN = "2026-12-20T08:30:00Z";

const PLATFORM: KeptApproval = {
  id: "aa",
  kind: "platform",
  title: "Platform definition",
  allows: "Jobs send the commands of this definition.",
  covers: [
    { label: "Platform", value: "mine" },
    { label: "Definition (SHA-256)", value: "ab".repeat(32) },
  ],
  given: GIVEN,
  note: null,
};
const AGENT: KeptApproval = {
  id: "bb",
  kind: "agentForwarding",
  title: "Agent forwarding",
  allows: "Sessions to this host forward your SSH agent.",
  covers: [
    { label: "Host", value: "Lab/r1.yaml" },
    { label: "Address", value: "10.0.0.1 port 22" },
  ],
  given: null,
  note: "It covers nothing any more: the host asks again.",
};

async function start(
  list: Partial<ApprovalList>,
  props: { shown?: boolean; active?: boolean } = {},
) {
  document.body.innerHTML = "";
  kept = { approvals: [], unreadable: [], unknown: [], ...list };
  shell = fakeShell();
  shell.answer("approvals_list", () => structuredClone(kept));
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(ApprovalsSection, { target, props });
  flushSync();
  await settle();
}

beforeEach(() => {
  inventory.dialog = null;
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  inventory.dialog = null;
});

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";
const click = async (selector: string) => {
  document.querySelector<HTMLButtonElement>(selector)!.click();
  await settle();
};

test("each approval shows what it covers and when it was given", async () => {
  await start({ approvals: [PLATFORM, AGENT] });
  const platform = "[data-approval=platform]";
  expect(text(`${platform} summary`)).toContain("Platform definition mine");
  expect(text(`${platform} [data-approval-given]`)).toBe(
    `given ${dateTimeText(new Date(GIVEN))}`,
  );
  expect(text(`${platform} dl`)).toContain("ab".repeat(32));
  // Kept before dates were: said, never made up.
  const agent = "[data-approval=agentForwarding]";
  expect(text(`${agent} [data-approval-given]`)).toBe("date not recorded");
  expect(text(`${agent} dl`)).toContain("10.0.0.1 port 22");
  expect(text(`${agent} [data-approval-note]`)).toContain("covers nothing");
  // What already runs is said to go on.
  const said = text("[data-approvals]");
  expect(said).toContain("until it ends");
  expect(said).toContain("the log folder it writes to");
  expect(said).toContain("Old logs stop being deleted at once");
});

test("the list is read again when it is shown, its pane is used, or the window gets the focus", async () => {
  const props = reactiveProps({ shown: true, active: true });
  await start({}, props);
  const listed = () => document.querySelectorAll("[data-approval]").length;
  expect(listed()).toBe(0);

  // An "always" answered in a terminal tab, Preferences out of sight.
  props.shown = props.active = false;
  await settle();
  kept.approvals = [AGENT];
  props.shown = props.active = true;
  await settle();
  expect(listed()).toBe(1);

  // Beside it, in the other pane of a split.
  props.active = false;
  await settle();
  kept.approvals = [AGENT, PLATFORM];
  props.active = true;
  await settle();
  expect(listed()).toBe(2);

  // In another window.
  kept.approvals = [];
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(text("[data-approvals-none]")).toBe("No approval is kept.");
});

test("with none kept it says so and offers nothing to take back", async () => {
  await start({});
  expect(text("[data-approvals-none]")).toBe("No approval is kept.");
  expect(
    document.querySelector<HTMLButtonElement>("[data-approvals-take-all]")!
      .disabled,
  ).toBe(true);
});

test("taking one back names it by its identity and reads the list again", async () => {
  await start({ approvals: [PLATFORM, AGENT] });
  shell.answer("approval_take_back", () => {
    kept.approvals = [PLATFORM];
    return null;
  });
  await click("[data-approval=agentForwarding] [data-approval-take-back]");
  expect(shell.called("approval_take_back").map((call) => call.args)).toEqual([
    { kind: "agentForwarding", id: "bb" },
  ]);
  expect(document.querySelector("[data-approval=agentForwarding]")).toBeNull();
  expect(document.querySelector("[data-approval=platform]")).not.toBeNull();
  expect(text("[data-approvals-said]")).toContain(
    "Taken back: Agent forwarding Lab/r1.yaml",
  );
});

test("one no longer kept, or a file that cannot be written, is said", async () => {
  await start({ approvals: [PLATFORM] });
  shell.answer("approval_take_back", () => {
    kept.approvals = [];
    throw { gone: true, message: "not kept" };
  });
  await click("[data-approval-take-back]");
  expect(text("[data-approvals-said]")).toContain("no longer kept");
  expect(document.querySelector("[data-approval]")).toBeNull();

  kept.approvals = [PLATFORM];
  await click("[data-approvals-refresh]");
  shell.answer("approval_take_back", () => {
    throw { gone: false, message: "approvals.json: access denied" };
  });
  await click("[data-approval-take-back]");
  expect(text("[data-approvals-said]")).toContain("access denied");
  expect(document.querySelector("[data-approval]")).not.toBeNull();
});

test("all are taken back only once confirmed, and a file that failed is named", async () => {
  await start({ approvals: [PLATFORM, AGENT] });
  shell.answer("approvals_take_back_all", () => {
    kept.approvals = [AGENT];
    return {
      taken: 1,
      failed: [{ file: "C:\\data\\agent_forwarding.json", reason: "denied" }],
    };
  });
  await click("[data-approvals-take-all]");
  expect(shell.called("approvals_take_back_all")).toHaveLength(0);
  const dialog = inventory.dialog!;
  expect(dialog.message).toContain("All 2 approvals");
  expect(dialog.message).toContain("Sessions already open");
  expect(dialog.message).toContain("log folder");

  expect(await dialog.onconfirm({})).toBeNull();
  await settle();
  expect(shell.called("approvals_take_back_all")).toHaveLength(1);
  expect(text("[data-approvals-said]")).toBe("1 approval taken back.");
  expect(text("[data-approvals-failed]")).toContain(
    "C:\\data\\agent_forwarding.json",
  );
  expect(text("[data-approvals-failed]")).toContain("denied");
  expect(document.querySelectorAll("[data-approval]")).toHaveLength(1);
});

test("a file that cannot be read, and what a newer version keeps, are said", async () => {
  await start({
    unreadable: [{ file: "/data/approvals.json", reason: "expected value" }],
    unknown: [{ file: "/data/remote_forwards.json", names: ["tunnels"] }],
  });
  expect(text("[data-approvals-unreadable]")).toContain("/data/approvals.json");
  expect(text("[data-approvals-unreadable]")).toContain("left as it is");
  expect(text("[data-approvals-unknown]")).toContain("tunnels");
  expect(text("[data-approvals-none]")).toBe("No other approval is kept.");
});
