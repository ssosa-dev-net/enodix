// The status line's multi-send item (#117): it says how many sessions the
// group holds and how many are production, lists the members with their
// state, and lets any of them leave or the group end.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, test, vi } from "vitest";
import GroupStatus from "./GroupStatus.svelte";
import { groupView } from "./groupState.svelte";
import { reactiveProps } from "../test/reactive.svelte";
import { fakeShell } from "../test/shell";
import type { GroupOverview, LayoutEdit } from "./layout";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  groupView.overview = null;
  document.body.innerHTML = "";
});

const OVERVIEW: GroupOverview = {
  revision: 4,
  sessions: 3,
  production: 1,
  members: [
    {
      window: 0,
      tab: 1,
      session: 11,
      name: "edge-1",
      production: false,
      link: "connected",
    },
    {
      window: 2,
      tab: 5,
      session: 12,
      name: "prod-1",
      production: true,
      link: "connected",
    },
    {
      window: 0,
      tab: 3,
      session: 13,
      name: "edge-2",
      production: false,
      link: "closed",
    },
  ],
};

function show(overview: GroupOverview | null = OVERVIEW) {
  const shell = fakeShell();
  shell.answer("group_overview", () => overview);
  const edits: LayoutEdit[] = [];
  const props = reactiveProps({
    groupSize: overview?.sessions ?? 0,
    groupRevision: 1,
    onedit: (edit: LayoutEdit) => void edits.push(edit),
  });
  component = mount(GroupStatus, { target: document.body, props });
  flushSync();
  return { shell, edits, props };
}

const item = () => document.querySelector("[data-status-group]");
const list = () => document.querySelector("[data-group-list]");

describe("the status line's multi-send item", () => {
  test("says how many sessions and how many production, while a group exists", async () => {
    show();

    await vi.waitFor(() => expect(item()).not.toBeNull());

    expect(item()?.textContent?.trim()).toBe(
      "Multi-send: 3 sessions, 1 production",
    );
  });

  test("says 0 production, and a single session in the singular", async () => {
    show({ ...OVERVIEW, sessions: 1, production: 0, members: [] });

    await vi.waitFor(() => expect(item()).not.toBeNull());

    expect(item()?.textContent?.trim()).toBe(
      "Multi-send: 1 session, 0 production",
    );
  });

  test("is not there without a group, and reads the list again when the group changes", async () => {
    const { shell, props } = show(null);
    props.groupSize = 0;
    flushSync();
    expect(item()).toBeNull();

    shell.answer("group_overview", () => OVERVIEW);
    props.groupSize = 3;
    props.groupRevision = 2;
    flushSync();
    await vi.waitFor(() => expect(item()).not.toBeNull());

    // The group ended in another window: the item goes.
    props.groupSize = 0;
    props.groupRevision = 3;
    flushSync();
    await vi.waitFor(() => expect(item()).toBeNull());
  });

  test("opens the list of members by name with each one's state", async () => {
    show();
    await vi.waitFor(() => expect(item()).not.toBeNull());

    (item() as HTMLElement).click();
    flushSync();

    const rows = [...document.querySelectorAll("[data-group-member]")];
    expect(rows.map((row) => row.getAttribute("data-group-member"))).toEqual([
      "edge-1",
      "prod-1",
      "edge-2",
    ]);
    expect(rows.map((row) => row.getAttribute("data-group-link"))).toEqual([
      "connected",
      "connected",
      "closed",
    ]);
    // Production is named in the list too.
    expect(rows[1].querySelector("[data-group-member-badge]")).not.toBeNull();
    expect(rows[0].querySelector("[data-group-member-badge]")).toBeNull();
    expect(rows[2].textContent).toMatch(/Disconnected/);
  });

  test("Leave takes a member out, whichever window shows it", async () => {
    const { edits } = show();
    await vi.waitFor(() => expect(item()).not.toBeNull());
    (item() as HTMLElement).click();
    flushSync();

    const leaves = document.querySelectorAll<HTMLElement>("[data-group-leave]");
    leaves[1].click();

    expect(edits).toEqual([{ kind: "leaveMember", window: 2, tab: 5 }]);
  });

  test("End group ends it and closes the list; Escape closes it too", async () => {
    const { edits } = show();
    await vi.waitFor(() => expect(item()).not.toBeNull());
    (item() as HTMLElement).click();
    flushSync();

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    flushSync();
    expect(list()).toBeNull();

    (item() as HTMLElement).click();
    flushSync();
    document.querySelector<HTMLElement>("[data-group-end]")!.click();
    flushSync();

    expect(edits).toEqual([{ kind: "endGroup" }]);
    expect(list()).toBeNull();
  });
});

describe("the count follows what changes without the group", () => {
  test("a host marked production while the group stands is counted at once", async () => {
    const { shell } = show({ ...OVERVIEW, production: 0 });
    await vi.waitFor(() =>
      expect(item()?.textContent?.trim()).toBe(
        "Multi-send: 3 sessions, 0 production",
      ),
    );

    // The workspace changed (an edit, a live reload): the same group, now
    // with a production member.
    shell.answer("group_overview", () => OVERVIEW);
    await vi.waitFor(async () => {
      await shell.emit("workspace-changed", {});
      flushSync();
      expect(item()?.textContent?.trim()).toBe(
        "Multi-send: 3 sessions, 1 production",
      );
    });
  });

  test("a workspace change with no group reads nothing", async () => {
    const { shell } = show(null);
    await shell.emit("workspace-changed", {});
    await shell.emit("workspace-changed", {});
    flushSync();
    expect(shell.called("group_overview")).toEqual([]);
  });

  test("a member swapped at the same group size is read again", async () => {
    const { shell, props } = show();
    await vi.waitFor(() => expect(item()).not.toBeNull());
    const before = shell.called("group_overview").length;

    props.groupRevision = 2;
    flushSync();

    await vi.waitFor(() =>
      expect(shell.called("group_overview").length).toBeGreaterThan(before),
    );
  });
});
