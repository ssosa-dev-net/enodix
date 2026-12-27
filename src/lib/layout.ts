// The window's tabs and panes, kept by the core (`enodix_core::layout`).
// Each edit returns the whole layout; the interface renders it and keeps
// what each tab holds (its session) itself, by tab id.

import { invoke } from "@tauri-apps/api/core";
import { hostSavesDone } from "./hostSaves";
import { testRun } from "./smokeRun";
import type { HostMove } from "./workspace";
import type { WorkspaceRoot } from "./madeFor";

export type TabId = number;
export type PaneId = number;
/** Where a split puts the new pane: on the right, or below. */
export type SplitDirection = "right" | "down";

export interface PaneNode {
  kind: "pane";
  id: PaneId;
  tabs: TabId[];
  /** The tab shown; null shows the connect view. */
  active: TabId | null;
}

export interface SplitNode {
  kind: "split";
  direction: SplitDirection;
  children: LayoutNode[];
  /** One share of the room per child, together 1 (#103). */
  shares: number[];
}

export type LayoutNode = PaneNode | SplitNode;

/**
 * A view shown in a tab (#68): which view it is and what it is about (a
 * host id, a run id), if anything. A view is open in one tab at most.
 */
export interface ViewRef {
  view: ViewName;
  subject: string | null;
}

/** The views that open as tabs. Later views add their name here. */
export type ViewName =
  | "preferences"
  | "job"
  | "run"
  | "configs"
  | "csv-import"
  | "nornir-import"
  | "ssh-config-import"
  | "securecrt-import"
  | "mobaxterm-import"
  | "putty-import"
  | "platforms"
  | "highlights"
  | "enrich"
  | "neighbours"
  | "checks"
  | "python-setup"
  | "files"
  | "forwards"
  | "tools"
  | "host"
  | "snippet";

/** What a tab holds: a session's terminal, or a view. */
export type TabKind = { kind: "session" } | ({ kind: "view" } & ViewRef);

export interface Layout {
  root: LayoutNode;
  activePane: PaneId;
  /**
   * This window's tabs in the app's multi-send group, in the order they
   * joined: what is typed in one of them reaches every member, in any
   * window (the shell routes it); a paste, as a group paste.
   */
  group: TabId[];
  /** How many members the group has, in every window (#87). */
  groupSize: number;
  /** Raised by every change to the group's members (#123): a group
   * paste's question asked before is out of date. */
  groupRevision: number;
  /** What each tab holds, by tab id. */
  kinds: Record<string, TabKind>;
  /**
   * The name the user gave a session tab, by tab id (#106). The core keeps
   * it, so it goes with the session into a window and back.
   */
  labels: Record<string, string>;
  /** Raised by every change: an older layout is out of date. */
  revision: number;
}

/** What a tab was, as a kept layout holds it (#104): never a login. */
export type SavedTab =
  | {
      kind: "host";
      host: string;
      /** "own": the host's own protocol. */
      protocol: "own" | "telnet" | "raw" | "serial";
      name: string;
      /** The name the user gave the tab. */
      label?: string;
    }
  | { kind: "local"; shell: string | null; label?: string }
  | { kind: "view"; view: string; subject: string | null };

/** What the app offers to bring back at a start. */
export interface OfferedLayout {
  /** In every window. */
  tabs: number;
  panes: number;
  /** How many of the windows are session windows (#233). */
  windows: number;
  /** The hosts' names, in reading order. */
  names: string[];
}

/** A session tab made by a restore: closed until the user connects it. */
export interface RestoredTab {
  tab: TabId;
  saved: SavedTab;
  /** Whether its host was production when the layout came back: what the
   * closed tab shows. The core decides again when it connects. */
  production: boolean;
}

export interface RestoredLayout {
  layout: Layout;
  tabs: RestoredTab[];
  /** What may connect at once: none, unless the user chose that, and then
   * never a production host. The core decides. */
  released: TabId[];
  /** When those were asked for (`Date.now()`), as the session windows' that
   * connect at once say it too; null: the user did not choose that. */
  together: number | null;
  /** Tabs left out, their host no longer in the workspace. */
  dropped: number;
  /** Its session windows (#233), for `openLayoutWindows` to open. */
  windows: number[];
}

/** The restored tabs a session window shows as its page loads (#233). */
export interface ClosedTabs {
  /** The workspace whose layout they are of. */
  workspace: WorkspaceRoot;
  tabs: RestoredTab[];
  /** As in `RestoredLayout`. */
  released: TabId[];
  together: number | null;
}

/** What the core let connect (#104). */
export interface ReleasedTabs {
  released: TabId[];
  /** Production tabs it left closed: each connects from its own button. */
  leftProduction: number;
}

/** The press of a closed tab's own button; `production`: whether the button
 * named its host as production. If the host became so since and the button
 * did not say, the core leaves the tab closed. */
export interface OwnButton {
  tab: TabId;
  production: boolean;
}

/**
 * Asks the core to let restored tabs connect. It decides from the workspace
 * as it is now: a production host (its own setting, its folder's, or a
 * production jump host) is released only when `restored` is that one tab
 * and `named` is it, the press of its own button, which said that it is
 * production: `named.production`. A tab not released here cannot open a
 * session.
 */
export async function connectRestored(
  workspace: WorkspaceRoot,
  restored: TabId[],
  named: OwnButton | null,
): Promise<ReleasedTabs> {
  // One marked production just now is not connected as a plain one (#494).
  await hostSavesDone();
  return invoke<ReleasedTabs>("layout_connect_restored", {
    workspace,
    restored,
    named,
  });
}

export type LayoutSource = { kind: "last" } | { kind: "named"; name: string };

/** What the last run left, to offer; null: nothing (#104). */
export function layoutOffer(): Promise<OfferedLayout | null> {
  return invoke<OfferedLayout | null>("layout_offer");
}

/** Declines the offered layout. */
export function dismissLayoutOffer(): Promise<void> {
  return invoke<void>("layout_dismiss_offer");
}

/** Reads a kept layout for `restoreLayout`, which then waits for no disk. */
export function readLayout(
  workspace: WorkspaceRoot,
  source: LayoutSource,
): Promise<void> {
  return invoke<void>("layout_read", { workspace, source });
}

/** Replaces the main window's layout with the one just read, its tabs closed;
 * its session windows are opened by `openLayoutWindows` then. */
export function restoreLayout(
  workspace: WorkspaceRoot,
  source: LayoutSource,
): Promise<RestoredLayout> {
  return invoke<RestoredLayout>("layout_restore", { workspace, source });
}

/** Opens the session windows of the layout just restored (#233), each
 * where it was, its tabs closed. Rejects with why one could not open, the
 * others being open. */
export function openLayoutWindows(windows: number[]): Promise<void> {
  return invoke<void>("layout_open_windows", { windows });
}

/** The layouts saved by name for the open workspace. */
export function layoutNames(): Promise<string[]> {
  return invoke<string[]>("layout_names");
}

export function saveLayoutNamed(
  workspace: WorkspaceRoot,
  name: string,
): Promise<void> {
  return invoke<void>("layout_save_named", { workspace, name });
}

export function deleteLayoutNamed(
  workspace: WorkspaceRoot,
  name: string,
): Promise<void> {
  return invoke<void>("layout_delete_named", { workspace, name });
}

export type LayoutEdit =
  /** `saved`: what the tab connects to, for a layout kept for later; none
   * for a session that cannot be kept (a quick connection, #104).
   * `workspace`: the root of the one its host is in (null: no host), so
   * that a layout kept for another one leaves the tab out (#518). */
  | { kind: "openTab"; saved?: SavedTab; workspace: WorkspaceRoot | null }
  /** Shows the view's tab if it is open, else opens one. `workspace`: the
   * root of the one its subject is in, as for `openTab`. */
  | {
      kind: "openView";
      view: ViewName;
      subject: string | null;
      workspace: WorkspaceRoot | null;
    }
  /** The view about `from` is about `to` now (its host moved, #99). */
  | { kind: "retargetView"; view: ViewName; from: string; to: string }
  /** The Files tabs follow hosts that were renamed or moved; the tab of a
   * deleted host whose id one of them took closes (#463). */
  | { kind: "moveFiles"; moves: HostMove[] }
  | { kind: "openTabBeside"; tab: TabId }
  | { kind: "activate"; tab: TabId }
  | { kind: "activatePane"; pane: PaneId }
  | { kind: "showConnectView"; pane: PaneId }
  | { kind: "nextTab" }
  | { kind: "previousTab" }
  | { kind: "closeTab"; tab: TabId }
  | { kind: "dismissTab"; tab: TabId }
  | { kind: "moveTabBy"; tab: TabId; offset: number }
  /** `index` counts the target pane's other tabs. */
  | { kind: "moveTab"; tab: TabId; pane: PaneId; index: number }
  /** The same for a tab just dragged here from another window (#209). */
  | { kind: "placeArrived"; tab: TabId; pane: PaneId; index: number }
  /** Gives a session tab a name of its own; null or empty gives the host's
   * back (#106). */
  | { kind: "renameTab"; tab: TabId; label: string | null }
  /** What a session tab connects to, for a layout kept for later (#104). */
  | { kind: "describeTab"; tab: TabId; saved: SavedTab | null }
  | { kind: "split"; pane: PaneId; direction: SplitDirection }
  | { kind: "closePane"; pane: PaneId }
  /** Moves the divider on the `direction` edge of the pane's branch (use
   * `edgePane`): `ratio` is what the part before it takes of the room the
   * two parts beside it share; null evens them. */
  | {
      kind: "setDivider";
      pane: PaneId;
      direction: SplitDirection;
      ratio: number | null;
    }
  /** `confirmed`: the user answered the join question; a production
   * session joins only then (the shell refuses it otherwise, #123). */
  | { kind: "joinGroup"; tab: TabId; confirmed: boolean }
  /** Every tab of the pane not yet in the group joins it. */
  | { kind: "joinPane"; pane: PaneId; confirmed: boolean }
  | { kind: "leaveGroup"; tab: TabId }
  /** A member of the group leaves, whichever window shows it (#117). */
  | { kind: "leaveMember"; window: number; tab: TabId }
  | { kind: "endGroup" };

export interface LayoutChanged {
  layout: Layout;
  /** The tab (openTab*) or pane (split) the edit created. */
  created: number | null;
}

/** A fresh layout: one empty pane. */
export function resetLayout(): Promise<Layout> {
  return invoke<Layout>("layout_reset");
}

/**
 * For the end-to-end test only (#141), in a run started with `--smoke`
 * (`testRun`); nothing in the app sets these. While the page holds a
 * promise in `__smokeHoldLayoutAnswers`, the core's answers wait for it, as
 * on a computer too busy to answer at once; once the page has set
 * `__smokeLayoutInFlight` (to 0), it counts the edits sent and not yet
 * answered.
 */
interface SmokeHooks {
  __smokeHoldLayoutAnswers?: Promise<void>;
  __smokeLayoutInFlight?: number;
}

export async function editLayout(edit: LayoutEdit): Promise<LayoutChanged> {
  const smoke = testRun.smoke ? (globalThis as SmokeHooks) : {};
  const counted = smoke.__smokeLayoutInFlight !== undefined;
  if (counted)
    smoke.__smokeLayoutInFlight = (smoke.__smokeLayoutInFlight ?? 0) + 1;
  try {
    const changed = await invoke<LayoutChanged>("layout_edit", { edit });
    if (smoke.__smokeHoldLayoutAnswers) await smoke.__smokeHoldLayoutAnswers;
    return changed;
  } finally {
    if (counted)
      smoke.__smokeLayoutInFlight = (smoke.__smokeLayoutInFlight ?? 1) - 1;
  }
}

/** The view `tab` shows, or null for a session tab (or an unknown one). */
export function viewOf(layout: Layout, tab: TabId): ViewRef | null {
  const kind = layout.kinds[String(tab)];
  return kind?.kind === "view"
    ? { view: kind.view, subject: kind.subject }
    : null;
}

/** Every pane, in reading order. */
export function panesOf(node: LayoutNode): PaneNode[] {
  return node.kind === "pane" ? [node] : node.children.flatMap(panesOf);
}

/**
 * The pane that names the divider after `node` in a split going the other
 * way round than its own parts: the last one in reading order, which has no
 * divider of its own in any deeper split (#103).
 */
export function edgePane(node: LayoutNode): PaneId {
  return node.kind === "pane"
    ? node.id
    : edgePane(node.children[node.children.length - 1]);
}

/** Where a member's session is (#117). */
export type GroupLink = "connecting" | "connected" | "closed";

/** One member of the multi-send group, in whatever window shows it. */
export interface GroupOverviewMember {
  window: number;
  tab: TabId;
  /** Its session, once known. */
  session: number | null;
  name: string;
  production: boolean;
  link: GroupLink;
}

/** The multi-send group as a list (#117): the core counts, in join order. */
export interface GroupOverview {
  revision: number;
  sessions: number;
  production: number;
  members: GroupOverviewMember[];
}

/** The group, for any window: the status line says it and lists it. */
export function groupOverview(): Promise<GroupOverview> {
  return invoke<GroupOverview>("group_overview");
}
