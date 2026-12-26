// Real windows (#77, #78): a run or a host's config history can leave the
// main window for a window of its own (on any monitor) and dock back as a
// tab. The shell opens and closes them; a detached window's label says
// what it shows (`main.ts`): `run-<run id>`, or `config-<host id in hex>`
// (a label takes no `.`). A session can too (#84): its window is
// `session-<n>`, n being the core's id for the window.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ClosedTabs, Layout, TabId } from "./layout";
import type { SessionRecord } from "./session";
import type { HostMove, WorkspaceView } from "./workspace";
import type { WorkspaceRoot } from "./madeFor";

const RUN_WINDOW_PREFIX = "run-";
const CONFIG_WINDOW_PREFIX = "config-";
const SESSION_WINDOW_PREFIX = "session-";

/** Whether this window is a session window (#84). */
export function isSessionWindow(): boolean {
  const label = getCurrentWindow().label;
  return (
    label.startsWith(SESSION_WINDOW_PREFIX) &&
    /^\d+$/.test(label.slice(SESSION_WINDOW_PREFIX.length))
  );
}

/** What a detached window shows. */
export type DetachedView =
  { kind: "run"; run: string } | { kind: "configs"; host: string };

/** The host id a config history window's label names, or null. */
function hostOfLabel(hex: string): string | null {
  if (hex.length === 0 || hex.length % 2 !== 0 || /[^0-9a-f]/.test(hex))
    return null;
  const bytes = new Uint8Array(hex.length / 2);
  for (let at = 0; at < bytes.length; at++)
    bytes[at] = parseInt(hex.slice(at * 2, at * 2 + 2), 16);
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

/** What this window shows on its own, or null in the main window. */
export function detachedView(): DetachedView | null {
  const label = getCurrentWindow().label;
  if (label.startsWith(RUN_WINDOW_PREFIX))
    return { kind: "run", run: label.slice(RUN_WINDOW_PREFIX.length) };
  if (label.startsWith(CONFIG_WINDOW_PREFIX)) {
    const host = hostOfLabel(label.slice(CONFIG_WINDOW_PREFIX.length));
    if (host !== null) return { kind: "configs", host };
  }
  return null;
}

/** Shows the run `run` in a window of its own (its window if open). */
export function detachRun(workspace: WorkspaceRoot, run: string) {
  return invoke<void>("window_detach_run", { workspace, run });
}

/** Shows the host `host`'s config history in a window of its own (its
 * window if open). */
export function detachConfigs(workspace: WorkspaceRoot, host: string) {
  return invoke<void>("window_detach_configs", { workspace, host });
}

/** Docks this detached window back: what it shows opens as a tab in the
 * main window, and this window closes. */
export function dockBack() {
  return invoke<void>("window_dock");
}

/** From a detached config history: the main window opens a backup of its
 * host and comes forward. */
export function backUpInMainWindow() {
  return invoke<void>("window_back_up");
}

/** This session window's id in the core (`session-<n>`), or null. */
export function thisSessionWindow(): number | null {
  return isSessionWindow()
    ? Number(getCurrentWindow().label.slice(SESSION_WINDOW_PREFIX.length))
    : null;
}

/**
 * Moves this window's tab `tab`, whose session `id` this window has given
 * up, to another window, which shows `snapshot` first: into the open
 * session window `into` (#85), or, when null, into a new session window,
 * whose inner size (CSS pixels) `size` keeps the terminal's columns and
 * rows. Resolves to this window's layout; null once this session window
 * closed, its last tab gone. `at`: where the tab was dropped (#209), as
 * `dropTab` said.
 */
export function openSessionWindow(
  tab: TabId,
  id: number,
  snapshot: string,
  size: { width: number; height: number },
  into: number | null = null,
  at: Point | null = null,
) {
  return invoke<Layout | null>("window_open_session", {
    tab,
    id,
    snapshot,
    ...size,
    into,
    at,
  });
}

/** A point of a page, in its pixels, or of the desktop, in physical ones. */
export interface Point {
  x: number;
  y: number;
}

/** What becomes of a dropped tab (#209): nothing, a tab of the window
 * `window` (0: the main one), or a window of its own. `at`: the point of
 * that window's page, or of the desktop; null where that is not known. */
export type Dropped = { at: Point | null } & (
  { kind: "stays" } | { kind: "into"; window: number } | { kind: "newWindow" }
);

/** A tab is dragged outside this window, the pointer at `at` of its page:
 * the window under it shows where the tab would go. */
export function tabDraggedOver(at: Point) {
  return invoke<void>("tab_drag_over", { ...at, ratio: devicePixelRatio });
}

/** The drag is over, or back in this window. */
export function tabDragLeft() {
  return invoke<void>("tab_drag_left");
}

/** This window's tab `tab` was dropped at `at` of its page, outside it: what
 * becomes of it. Moves nothing. */
export function dropTab(tab: TabId, at: Point) {
  return invoke<Dropped>("tab_drop", { tab, ...at, ratio: devicePixelRatio });
}

/** Calls `handler` with where on this page a tab of another window is
 * dragged; null once it is gone. */
export function onTabDraggedOver(
  handler: (at: Point | null) => void,
): Promise<UnlistenFn> {
  // This window's own: a plain `listen` hears every window's.
  return getCurrentWebviewWindow().listen<Point | null>(
    "tab-drag-over",
    (event) => handler(event.payload),
  );
}

/** A session a session window takes. */
export interface TakenSession {
  session: number;
  tab: TabId;
  /** Null: the page was reloaded, and what it showed is lost. */
  snapshot: string | null;
  record: SessionRecord | null;
}

/** This session window's sessions, once one moved here, its restored tabs
 * still closed (null: none, #233), and its layout. */
export function takeSessions() {
  return invoke<{
    sessions: TakenSession[];
    closed: ClosedTabs | null;
    layout: Layout;
  }>("session_window_take");
}

/** The session of the tab `tab` moved into this open session window
 * (#85), and the window's layout. */
export function takeTab(tab: TabId) {
  return invoke<{ session: TakenSession; layout: Layout }>(
    "session_window_take_tab",
    { tab },
  );
}

/** Calls `handler` with each tab moved into this open session window, and
 * where on the page it was dropped, if it was dragged here (#209). */
export function onTabArrived(
  handler: (tab: TabId, at: Point | null) => void,
): Promise<UnlistenFn> {
  // This window's own: a plain `listen` hears every window's.
  return getCurrentWebviewWindow().listen<{ tab: TabId; at: Point | null }>(
    "session-tab-arrived",
    (event) => handler(event.payload.tab, event.payload.at),
  );
}

/** Hosts were renamed or moved: the workspace with their new ids, and this
 * window's layout, whose Files tabs follow them. */
export interface HostsMoved {
  workspace: WorkspaceView;
  moves: HostMove[];
  layout: Layout | null;
}

/** Calls `handler` in a session window when hosts were renamed or moved in
 * the main one (#463). */
export function onHostsMovedElsewhere(
  handler: (moved: HostsMoved) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<HostsMoved>("hosts-moved", (event) =>
    handler(event.payload),
  );
}

/** A session tab given back to the main window. */
export interface Docking {
  tab: TabId;
  /** Its session, given up. */
  id: number;
  snapshot: string;
}

/** Docks this session window's tab back into the main window (its
 * session given up, `snapshot` its terminal). Resolves to this window's
 * layout; null once it closed, that being its last tab. `at`: where on the
 * main window's page the tab was dropped (#209). */
export function dockSession(
  tab: TabId,
  id: number,
  snapshot: string,
  at: Point | null = null,
) {
  return invoke<Layout | null>("session_dock", { tab, id, snapshot, at });
}

/** Docks every tab given back into the main window, in order (#85). */
export function dockAll(docking: Docking[]) {
  return invoke<Layout | null>("session_dock_all", { docking });
}

/** Closes this session window and its sessions (its last tab was
 * closed). */
export function closeSessionWindow() {
  return invoke<void>("session_window_close");
}

/** An open session window, named by the session its active tab shows, or
 * the host of its closed one. */
export interface ListedWindow {
  window: number;
  /** Empty while that is not known. */
  name: string;
}

/** The open session windows (#85). */
export function listSessionWindows() {
  return invoke<ListedWindow[]>("session_windows_list");
}

/** Calls `handler` with the open session windows whenever they change. */
export function onSessionWindows(
  handler: (list: ListedWindow[]) => void,
): Promise<UnlistenFn> {
  return listen<ListedWindow[]>("session-windows", (event) =>
    handler(event.payload),
  );
}

/** A session window whose page stopped answering (#120), as the main
 * window is told: the names of the sessions it shows. */
export interface NotAnswering {
  window: number;
  names: string[];
}

/** Calls `handler` each time a session window's page stops answering
 * (`answering`: false) or answers again (true). */
export function onSessionWindowAnswering(
  handler: (window: NotAnswering, answering: boolean) => void,
): Promise<UnlistenFn[]> {
  const main = getCurrentWebviewWindow();
  return Promise.all([
    main.listen<NotAnswering>("session-window-not-answering", (event) =>
      handler(event.payload, false),
    ),
    main.listen<NotAnswering>("session-window-answering", (event) =>
      handler(event.payload, true),
    ),
  ]);
}

/** Takes the sessions of the session window `window`, which does not
 * answer, into the main window (without their earlier output) and closes
 * it (#120). */
export function takeBackSessions(window: number) {
  return invoke<void>("session_window_take_back", { target: window });
}

/** The shell's question to this session window's page, every 2 s (#120):
 * answered as soon as the page runs; a page that leaves it unanswered for
 * 10 s is said to the main window. */
export function onAnswerCheck(handler: () => void): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<null>("answer-check", () =>
    handler(),
  );
}

/** This session window's page answers the shell's question (#120). */
export function sayAnswering() {
  return invoke<void>("session_window_answering");
}

/** A session the main window is given (docked back, or from a session
 * window that died: `snapshot` null). */
export interface ArrivedSession {
  session: number;
  tab: TabId;
  snapshot: string | null;
  record: SessionRecord | null;
  layout: Layout;
  /** Where on this page it was dropped, if it was dragged here (#209). */
  at?: Point | null;
}

/** Calls `handler` in the main window when it is given the restored tabs,
 * still closed, of a session window that died or could not be opened
 * (#233): `closed` is every closed tab it has then. */
export function onClosedArrived(
  handler: (arrived: { closed: ClosedTabs; layout: Layout }) => void,
): Promise<UnlistenFn> {
  return listen<{ closed: ClosedTabs; layout: Layout }>(
    "closed-arrived",
    (event) => handler(event.payload),
  );
}

/** Calls `handler` with each session the main window is given. */
export function onSessionArrived(
  handler: (arrived: ArrivedSession) => void,
): Promise<UnlistenFn> {
  return listen<ArrivedSession>("session-arrived", (event) =>
    handler(event.payload),
  );
}

/**
 * The terminal used last, in any window (#86): where the main window's
 * Snippets view sends.
 */
export interface SnippetTarget {
  window: number;
  tab: TabId;
  session: number;
  name: string;
  /** In the multi-send group (#87): a snippet goes to every member. */
  member: boolean;
}

/** Tells the app that this window's terminal in `tab` took the keyboard. */
export function terminalUsed(tab: TabId) {
  return invoke<void>("terminal_used", { tab }).catch(() => {});
}

/** The terminal used last (null: none, or gone). */
export function snippetTarget() {
  return invoke<SnippetTarget | null>("snippet_target");
}

/** Calls `handler` (in the main window) whenever the terminal used last
 * changes. */
export function onSnippetTarget(
  handler: (target: SnippetTarget | null) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<SnippetTarget | null>(
    "snippet-target",
    (event) => handler(event.payload),
  );
}

/** Sends the snippet `name` to the terminal `target` in a session window,
 * which fills it in, asks what it must over that pane and comes forward. */
export function sendSnippetTo(
  workspace: WorkspaceRoot,
  target: SnippetTarget,
  name: string,
) {
  return invoke<void>("snippet_send_to", {
    workspace,
    target: target.window,
    tab: target.tab,
    id: target.session,
    name,
  });
}

/** A snippet the main window sends to a session window's tab: the one of
 * that name in the workspace at `workspace`. */
export interface SentSnippet {
  tab: TabId;
  workspace: WorkspaceRoot;
  name: string;
}

/** Calls `handler` with each snippet the main window sends to one of
 * this session window's tabs. */
export function onSnippetSend(
  handler: (send: SentSnippet) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<SentSnippet>(
    "snippet-send",
    (event) => handler(event.payload),
  );
}

/** What a session window asks of the main window for one of its
 * sessions (#86). */
export type MainRequest =
  | { kind: "details" }
  | { kind: "passwordLogin"; reason: string }
  | { kind: "connect" }
  /** Open the host with the system's ssh client, in the main window
   * (#129): the app's SSH could not negotiate with the device. */
  | { kind: "systemSsh" };

/** Asks the main window to do `request` for the session of this session
 * window's tab `tab`; the main window comes forward. */
export function askMainWindow(tab: TabId, request: MainRequest) {
  return invoke<void>("main_window_request", { tab, request });
}

/** A session window's request as the main window is told it: with the
 * session's record, and its host in the workspace at `workspace`, the one
 * open when it was asked. */
export type MainRequested = MainRequest & {
  record: SessionRecord | null;
  workspace: WorkspaceRoot;
  host: string;
};

/** Calls `handler` (in the main window) with each request. */
export function onMainWindowRequest(
  handler: (request: MainRequested) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<MainRequested>(
    "main-window-request",
    (event) => handler(event.payload),
  );
}

/** Asks the main window to connect the host `host`, asking its
 * credentials there (#88: from a session window's palette, for a host
 * without a profile); it comes forward. */
export function connectFromMain(workspace: WorkspaceRoot, host: string) {
  return invoke<void>("main_window_connect", { workspace, host });
}

/** How many sessions of the session windows are live (#88), only those
 * to hosts of the workspace at `workspace` when given; 0 if it cannot be
 * told (then only the main window's own are asked about). */
export async function liveInSessionWindows(
  workspace: WorkspaceRoot | null = null,
): Promise<number> {
  try {
    return await invoke<number>("session_windows_live", { workspace });
  } catch {
    return 0;
  }
}

/** What the Files tabs of the session windows have that closing them would
 * lose (#167): transfers running or waiting, and tabs with unsaved text. */
export interface FilesActivity {
  transfers: number;
  edits: number;
}

/** What the session windows' Files tabs have to lose, as the closing
 * questions add it to the main window's own; none if it cannot be told. */
export async function filesInSessionWindows(): Promise<FilesActivity> {
  try {
    return await invoke<FilesActivity>("session_windows_files");
  } catch {
    return { transfers: 0, edits: 0 };
  }
}

/** Tells the core what this window's Files tab `tab` would lose if it
 * closed (#167), for the app's quit question; the core forgets it with the
 * tab. */
export function reportFilesActivity(
  tab: TabId,
  transfers: number,
  unsaved: boolean,
) {
  return invoke<void>("files_activity", { tab, transfers, unsaved });
}

/** Where `live` sessions are, `elsewhere` of them in session windows, as
 * the closing questions add it after their count (#88). */
export function inSessionWindows(live: number, elsewhere: number): string {
  if (elsewhere === 0) return "";
  if (elsewhere === live)
    return live === 1 ? ", in a session window" : ", in session windows";
  return ` (${elsewhere} in session windows)`;
}

/** Closes, in every session window, the sessions to hosts of the
 * workspace at `workspace` (#88: switched away from, closing them). */
export function closeWorkspaceSessionsElsewhere(workspace: WorkspaceRoot) {
  return invoke<void>("session_windows_close_workspace", { workspace });
}

/** Closes the Files tabs of every session window (#167) and its restored
 * tabs still closed (#233): the main window switched workspace, whatever it
 * chose about the sessions. */
export function closeSessionWindowFiles() {
  return invoke<void>("session_windows_close_files");
}

/** Closes the main window, and so every window (#88). */
export function closeMainWindow() {
  return invoke<void>("main_window_close");
}

/** The core's id for the main window. */
export const MAIN_WINDOW_ID = 0;

/** Closes every detached window (their jobs go on). */
export function closeDetachedWindows() {
  return invoke<void>("windows_close_detached");
}

/** Calls `handler` with each run docked back into the main window. */
export function onDockRun(handler: (run: string) => void): Promise<UnlistenFn> {
  return listen<string>("dock-run", (event) => handler(event.payload));
}

/** Calls `handler` with each host whose config history docked back. */
export function onDockConfigs(
  handler: (host: string) => void,
): Promise<UnlistenFn> {
  return listen<string>("dock-configs", (event) => handler(event.payload));
}

/** Calls `handler` with each host a detached config history asks to back
 * up. */
export function onBackUpHost(
  handler: (host: string) => void,
): Promise<UnlistenFn> {
  return listen<string>("back-up-host", (event) => handler(event.payload));
}
