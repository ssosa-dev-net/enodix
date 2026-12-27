<script lang="ts">
  // A session window (#84, #85): sessions moved out of the main window, on
  // any monitor. The app's own frame (#80) with tabs and split panes, as
  // in the main window, each session with its header and terminal, and
  // the status line; no rail, side views, connect view or view tabs but
  // Files (#167): a host's Files tab opens here, with a connection of its
  // own (the session's menu, "Files"), and closing the window asks about
  // its transfers and unsaved text as the main window's tab does. Its
  // sessions take part in the app's multi-send group (#87): they join and
  // leave here, show its marker and size, and a paste in a member is
  // planned and asked here for every member, wherever it is. What it
  // shows of each session comes from the app's record of it, not from
  // the window that gave it up. Dock back
  // (its menu, Ctrl+Shift+N) returns a session to a tab of the main
  // window; Dock all back returns them all. Closing the window with live
  // sessions asks: dock them back, close them, or cancel (#88). The
  // window closes itself once its last tab has gone. Its palette (Ctrl+K)
  // connects a host into this window and sends a snippet to its active
  // terminal (#88). A window a kept layout brought back (#233) opens with
  // closed tabs, as the main window's are: each connects from its own
  // button, or all but the production hosts at once.
  import { tick, untrack } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { listen } from "@tauri-apps/api/event";
  import Lazy from "./lib/Lazy.svelte";
  import * as views from "./lib/viewLoaders";
  import { VIEWS } from "./lib/views";
  import { activeTransfers, unsavedEdit } from "./lib/fileTransfers.svelte";
  import { followProfiles, refreshProfiles } from "./lib/profiles.svelte";
  import ClosedTab from "./lib/ClosedTab.svelte";
  import { closedTarget, movedTab, savedOf } from "./lib/closedTabs";
  import RestoreBar from "./lib/RestoreBar.svelte";
  import CommandPalette from "./lib/CommandPalette.svelte";
  import ConfirmClose from "./lib/ConfirmClose.svelte";
  import ConfirmCloseWindow from "./lib/ConfirmCloseWindow.svelte";
  import ConfirmJoin from "./lib/ConfirmJoin.svelte";
  import PasteConfirm, { type PasteMember } from "./lib/PasteConfirm.svelte";
  import PaneView, {
    type PaneHandlers,
    type TabInfo,
  } from "./lib/PaneView.svelte";
  import { sessionPaletteActions } from "./lib/paletteActions";
  import { connectedTo } from "./lib/recentHosts";
  import SessionMenu, {
    type SessionAction,
    type SessionMove,
  } from "./lib/SessionMenu.svelte";
  import SnippetVariables from "./lib/SnippetVariables.svelte";
  import StatusLine from "./lib/StatusLine.svelte";
  import ConfirmCloseJumps from "./lib/ConfirmCloseJumps.svelte";
  import { closingJumps } from "./lib/jumps.svelte";
  import { followUserInput } from "./lib/userInput";
  import ButtonBar from "./lib/ButtonBar.svelte";
  import TerminalSession from "./lib/TerminalSession.svelte";
  import {
    connectRestored,
    editLayout,
    panesOf,
    viewOf,
    type ClosedTabs,
    type Layout,
    type LayoutEdit,
    type OwnButton,
    type SavedTab,
    type TabId,
  } from "./lib/layout";
  import {
    askForKeys,
    giveToWaitingCard,
    givingKeys,
    keyMark,
    keysAsked,
  } from "./lib/keys";
  import { PaneRects, sessionWindowSize } from "./lib/paneRects.svelte";
  import {
    joinConfirmations,
    NO_SAFETY,
    type ShownControlLine,
    type GuardedLine,
  } from "./lib/paste";
  import {
    expandForMembers,
    GroupPaste,
    onLayoutChanged,
    sessionSafety,
  } from "./lib/groupPaste";
  import {
    currentWorkspace,
    onWorkspaceChanged,
    type Environment,
    type Host,
    type PasteSafety,
  } from "./lib/workspace";
  import { addressBesides, hostConnection } from "./lib/hostConnect";
  import { belongsElsewhere, type WorkspaceRoot } from "./lib/madeFor";
  import { hostLogin } from "./lib/credentials";
  import {
    hostRole,
    hostSafety,
    inventory,
    setWorkspace,
    workspaceHere,
  } from "./lib/inventory.svelte";
  import {
    fontStack,
    showInterfaceSize,
    showTheme,
    loadPreferences,
    preferences,
    zoomFont,
    type Preferences,
  } from "./lib/preferences.svelte";
  import {
    appName,
    sessionRecord,
    type SessionRecord,
    type SessionSource,
    type SessionState,
  } from "./lib/session";
  import {
    trackSessionWindows,
    windowMoves,
  } from "./lib/sessionWindows.svelte";
  import { expandSnippetForSession } from "./lib/workspace";
  import {
    askMainWindow,
    closeSessionWindow,
    connectFromMain,
    dockAll,
    dockSession,
    onAnswerCheck,
    onHostsMovedElsewhere,
    onSnippetSend,
    onTabArrived,
    reportFilesActivity,
    sayAnswering,
    terminalUsed,
    openSessionWindow,
    MAIN_WINDOW_ID,
    takeSessions,
    takeTab,
    type Docking,
    type Point,
    type TakenSession,
  } from "./lib/windows";
  import {
    dragRefusal,
    dropPlace,
    followTabDrags,
    TabDragOut,
  } from "./lib/tabDrag.svelte";

  /** A tab's session: how its terminal takes it, and the app's record. */
  interface WindowSession {
    source: SessionSource;
    record: SessionRecord;
    /** A restored tab still closed (#233): what it is kept as, the
     * workspace whose layout it is of, and whether its host is production,
     * as the core said last. */
    restored?: {
      saved: SavedTab;
      workspace: WorkspaceRoot;
      production: boolean;
    };
  }

  /** The tabs and panes, as the core keeps them; null until taken. */
  // The idle lock of the vault (#96) counts this window's input too.
  followUserInput();

  let layout = $state<Layout | null>(null);
  /** Each tab's session, by tab id. */
  let sessions = $state<Record<TabId, WindowSession>>({});
  /** Each tab's session state, as its terminal reports it. */
  let states = $state<Record<TabId, SessionState["state"]>>({});
  /** Each tab's terminal size, for the status line. */
  let sizes = $state<Record<TabId, { cols: number; rows: number }>>({});
  /** Each tab's terminal. */
  const terminals: Record<TabId, TerminalSession | null> = {};
  let error = $state<string | null>(null);
  /** The tab whose closing waits for the user's yes. */
  let closing = $state<TabId | null>(null);
  /** The tab's context menu, when open. */
  let tabMenu = $state<{
    x: number;
    y: number;
    entries: SessionAction[];
  } | null>(null);
  let focusRequest = $state(0);
  /** Asks that the active terminal take the keys (#141), as App's. */
  function requestKeys(mark?: number) {
    askForKeys(mark);
    focusRequest += 1;
  }
  /** Set while sessions leave: no other move meanwhile. */
  let moving = false;
  /** A snippet waiting for the user to give its variables a value (#86). */
  /** `group`: sent to the multi-send group, decided when first sent. */
  let asking = $state<{
    tab: TabId;
    name: string;
    names: string[];
    group: boolean;
    /** The workspace whose snippet it is, by its root (#518). */
    workspace: WorkspaceRoot;
  } | null>(null);
  /** A production tab waiting for the user's yes before joining (#87). */
  let joining = $state<{
    tab: TabId;
    production: string[];
    answer: (join: boolean) => void;
  } | null>(null);
  /** Closing the window, waiting for the user to dock back, close or
   * cancel (#88): the names of its live sessions. */
  let closingWindow = $state<{
    live: string[];
    production: boolean;
    /** Transfers its Files tabs have running or waiting (#167). */
    transfers: number;
    /** Its Files tabs holding text edited and not saved (#167). */
    edits: number;
  } | null>(null);
  /** A Files tab whose closing would cancel its transfers or drop unsaved
   * text, waiting for the user's yes (#167). */
  let closingFiles = $state<{ tab: TabId } | null>(null);
  /** Whether the palette is open (#88). */
  let palette = $state(false);
  /** What the palette opens with: ">" for the snippets. */
  let paletteQuery = $state("");
  /** Tabs opened here whose record was fetched from the app (#88). */
  const recordsFetched = new Set<TabId>();
  /** A paste to the multi-send group waiting for the user's yes (#87). */
  let groupPasteQuestion = $state<{
    /** The tab pasted in, over whose terminal the question is shown. */
    tab: TabId;
    text: string;
    lineCount: number;
    environment: Environment | null;
    members: PasteMember[];
    controls: boolean;
    controlLines: ShownControlLine[];
    controlLineCount: number;
    markerRemoved: boolean;
    guarded: GuardedLine[];
    answer: (send: boolean) => void;
  } | null>(null);

  void loadPreferences();
  // Changed in another window (zoom, theme): shown here too.
  void listen<Preferences>("preferences-changed", (event) => {
    preferences.current = event.payload;
  });
  trackSessionWindows();

  $effect(() => {
    showTheme();
    showInterfaceSize();
    document.documentElement.style.setProperty(
      "--font-mono",
      fontStack(preferences.current.fontFamily),
    );
  });

  // Ctrl+scroll sizes the terminal font (TerminalSession), never the page.
  window.addEventListener(
    "wheel",
    (event) => {
      if (event.ctrlKey) event.preventDefault();
    },
    { passive: false },
  );

  /** Shows `next` unless a newer layout is already shown. */
  function adopt(next: Layout) {
    if (layout === null || next.revision > layout.revision) layout = next;
    forgetClosedTabs();
  }

  /** Gives the tab a terminal for a session taken over from elsewhere. */
  function receive(taken: TakenSession) {
    if (sessions[taken.tab]) return;
    const record = taken.record ?? {
      name: `Session ${taken.session}`,
      title: `Session ${taken.session}`,
      address: null,
      jumpHost: null,
      host: null,
      workspace: null,
      safety: NO_SAFETY,
      role: null,
      insecure: null,
    };
    sessions[taken.tab] = {
      source: { kind: "adopt", id: taken.session, snapshot: taken.snapshot },
      record,
    };
  }

  // A tab moved here while this page is open: taken once (one already
  // taken as the page loaded is skipped).
  void onTabArrived(async (tab, at) => {
    if (sessions[tab]) return;
    const mark = keyMark();
    try {
      const taken = await takeTab(tab);
      receive(taken.session);
      const place = at && dropPlace(at, null);
      adopt(taken.layout);
      requestKeys(mark);
      void followHosts();
      // Dragged here (#209): to the pane and place it was dropped at.
      if (place)
        await edit({ kind: "placeArrived", tab, ...place }, undefined, false);
    } catch (reason) {
      error = `A session could not move here: ${reason}`;
    }
  });

  // The group changed in another window: its markers and size here too.
  void onLayoutChanged((next) => adopt(next));

  // Hosts were renamed or moved in the main window (#463): the workspace
  // read here, the sessions to them and the Files tabs follow at once, so
  // that a production host is still known as one.
  void onHostsMovedElsewhere(({ workspace, moves, layout: next }) => {
    if (inventory.workspace?.root === workspace.root)
      inventory.workspace = workspace;
    for (const { record } of Object.values(sessions)) {
      const move = moves.find((each) => each.from === record.host);
      if (move && record.workspace === workspace.root) record.host = move.to;
    }
    for (const { restored } of Object.values(sessions))
      if (restored?.workspace === workspace.root)
        restored.saved = movedTab(restored.saved, moves) ?? restored.saved;
    refreshClosed();
    if (next) adopt(next);
  });

  takeSessions().then(
    async ({ sessions: taken, closed, layout: shown }) => {
      for (const each of taken) receive(each);
      if (closed) await receiveClosed(closed);
      adopt(shown);
      if (closed) openRestored(closed.released, closed.together);
      void followHosts();
    },
    (reason) => (error = String(reason)),
  );

  /** What the closed tab for `saved` shows, and what it connects to. */
  function closedSession(
    restored: NonNullable<WindowSession["restored"]>,
  ): WindowSession | null {
    const closed = closedTarget(restored.saved, restored.workspace);
    if (!closed) return null;
    const { target, name, title, address, host, workspace, safety, role } =
      closed;
    return {
      source: { kind: "target", target, name, title },
      record: {
        name,
        title,
        address,
        jumpHost: null,
        host,
        workspace,
        safety,
        role,
        insecure: null,
      },
      restored,
    };
  }

  /** Shows the tabs of a kept layout, closed (#233), with what the workspace
   * the app has open says of their hosts. */
  async function receiveClosed({ workspace, tabs }: ClosedTabs) {
    await readHosts(workspace);
    for (const { tab, saved, production } of tabs) {
      const session = closedSession({ saved, workspace, production });
      if (session) sessions[tab] = session;
    }
  }

  /** Reads the workspace the app has open, if a session here is to a host of
   * it: its host's environment then follows what the workspace says
   * (`safetyOf`), as in the main window. */
  async function followHosts() {
    const hosts = Object.values(sessions).filter(
      ({ record }) =>
        record.host !== null && record.workspace !== inventory.workspace?.root,
    );
    if (hosts.length === 0) return;
    try {
      const open = await currentWorkspace();
      if (open && hosts.some(({ record }) => record.workspace === open.root)) {
        setWorkspace(open);
        refreshClosed();
      }
    } catch {
      // Marked as when they opened.
    }
  }

  /** Reads the workspace the app has open, if it is `workspace` (that of
   * the closed tabs), and shows their hosts by it. */
  async function readHosts(
    workspace = sessions[closedTabs[0]]?.restored?.workspace,
  ) {
    try {
      const open = await currentWorkspace();
      if (open?.root !== workspace) return;
      setWorkspace(open);
      refreshClosed();
    } catch {
      // Shown as they were known.
    }
  }

  /** The closed tabs show their hosts as the workspace has them now. */
  function refreshClosed() {
    for (const [key, { restored }] of Object.entries(sessions)) {
      const session = restored && closedSession(restored);
      if (session) sessions[Number(key)] = session;
    }
  }

  /** Restored tabs still closed. */
  const closedTabs = $derived(
    Object.keys(sessions)
      .map(Number)
      .filter((tab) => sessions[tab].restored),
  );

  /** Asks the core to connect the closed tabs `tabs` (#104), as the main
   * window does: `named` is the one whose own button was pressed. A
   * production host it left closed shows as one from then on. */
  async function connectClosed(tabs: TabId[], named: OwnButton | null) {
    const workspace = sessions[tabs[0]]?.restored?.workspace;
    if (!workspace) return;
    const mark = keyMark();
    let result;
    try {
      result = await connectRestored(workspace, tabs, named);
    } catch (reason) {
      error = `The tabs could not be connected: ${reason}`;
      return;
    }
    openRestored(result.released, named === null ? Date.now() : null, mark);
    for (const tab of tabs) {
      const restored = sessions[tab]?.restored;
      if (restored && !result.released.includes(tab))
        restored.production = true;
    }
    // It may have become production since this window read the workspace: an
    // edit made in the main window is not told here.
    if (named && !result.released.includes(named.tab)) await readHosts();
  }

  /** Opens the sessions of the closed tabs `tabs`, which the core released.
   * `together`: when they were asked for, if no one of them was (#488).
   * `mark`: the `keyMark()` then, if an answer was waited for. */
  function openRestored(tabs: TabId[], together: number | null, mark?: number) {
    for (const tab of tabs) {
      const session = sessions[tab];
      if (!session?.restored || session.source.kind !== "target") continue;
      session.source = {
        ...session.source,
        restored: true,
        together: together ?? undefined,
      };
      session.restored = undefined;
    }
    if (tabs.length > 0) requestKeys(mark);
  }

  /** Layout edits sent and not answered yet (#141, as in App). */
  let pendingEdits = 0;

  /** Edits the layout; `prepare` is given the created tab first. Edits
   * naming a tab or pane already gone do nothing. `ask`: the user's edit,
   * whose active terminal takes the keys unless they move meanwhile
   * (#141); false for one that follows where the keys are. */
  async function edit(
    change: LayoutEdit,
    prepare?: (created: number) => void,
    ask = true,
  ): Promise<void> {
    if (ask) askForKeys();
    let changed;
    pendingEdits += 1;
    try {
      changed = await editLayout(change);
    } catch {
      return;
    } finally {
      pendingEdits -= 1;
    }
    if (changed.created !== null) prepare?.(changed.created);
    adopt(changed.layout);
    // Also if the layout stays as it is: a click on the active tab.
    void tick().then(cardTakesKeys);
  }

  const panes = $derived(layout ? panesOf(layout.root) : []);
  const activePane = $derived(
    panes.find((pane) => pane.id === layout?.activePane) ?? null,
  );
  /** Where each tab is: its pane, and whether that pane shows it. */
  const placement = $derived(
    new Map(
      panes.flatMap((pane) =>
        pane.tabs.map((tab) => [
          tab,
          { pane: pane.id, shown: pane.active === tab },
        ]),
      ),
    ),
  );
  /** Every tab, in reading order. */
  const tabOrder = $derived(panes.flatMap((pane) => pane.tabs));
  /** The Files tabs (#167): each with the host whose files it shows. */
  const viewTabs = $derived(
    layout
      ? Object.keys(layout.kinds).flatMap((key) => {
          const tab = Number(key);
          const shows = viewOf(layout!, tab);
          return shows ? [{ tab, ...shows }] : [];
        })
      : [],
  );
  /** The host whose files `tab` shows, by its id now (#463). */
  const filesHost = (tab: TabId) =>
    viewTabs.find((item) => item.tab === tab)?.subject ?? "";

  /** The tabs showing sessions, in reading order. */
  const sessionTabs = $derived(
    tabOrder.filter((tab) => !layout || !viewOf(layout, tab)),
  );

  /** Those with a session of this run: a closed tab (#233) has none to dock
   * back. */
  const openTabs = $derived(
    sessionTabs.filter((tab) => !sessions[tab]?.restored),
  );

  /** What closing the window would lose in its Files tabs (#167). */
  function filesAtStake(): { transfers: number; edits: number } {
    let transfers = 0;
    let edits = 0;
    for (const item of viewTabs) {
      if (item.view !== "files" || !item.subject) continue;
      transfers += activeTransfers(item.subject);
      if (unsavedEdit(item.subject)) edits += 1;
    }
    return { transfers, edits };
  }

  // The core keeps what each Files tab would lose, for the app's quit
  // question (#167); it forgets a tab's with the tab.
  const reported = new Map<TabId, string>();
  $effect(() => {
    for (const item of viewTabs) {
      if (item.view !== "files" || !item.subject) continue;
      const transfers = activeTransfers(item.subject);
      const unsaved = unsavedEdit(item.subject);
      const said = `${transfers}/${unsaved}`;
      if (reported.get(item.tab) === said) continue;
      reported.set(item.tab, said);
      void reportFilesActivity(item.tab, transfers, unsaved).catch(() => {});
    }
    for (const tab of [...reported.keys()])
      if (!viewTabs.some((item) => item.tab === tab)) reported.delete(tab);
  });

  /** The active pane follows the keyboard (#141), as App's `followKeys`. */
  function followKeys() {
    if (pendingEdits > 0 || keysAsked() || !layout) return;
    const holder =
      document.activeElement?.closest<HTMLElement>(".slot[data-tab]");
    const tab = Number(holder?.dataset.tab);
    const place = Number.isInteger(tab) ? placement.get(tab) : undefined;
    if (place && !(place.shown && place.pane === layout.activePane))
      void edit({ kind: "activate", tab }, undefined, false);
  }
  $effect(() => {
    void layout;
    untrack(followKeys);
  });
  $effect(() => {
    // Where the panes are is known a moment after the layout.
    void [layout, focusRequest, rects];
    cardTakesKeys();
  });

  /** A card that waits in the view of the active pane has the keys (#653),
   * unless an edit on its way is about to change which pane that is. */
  function cardTakesKeys() {
    if (pendingEdits === 0) giveToWaitingCard();
  }
  const activeTab = $derived(activePane?.active ?? null);

  /** Drops the sessions of tabs no longer in the layout. */
  function forgetClosedTabs() {
    for (const key of Object.keys(sessions)) {
      const tab = Number(key);
      if (!placement.has(tab)) {
        delete sessions[tab];
        delete states[tab];
        delete sizes[tab];
      }
    }
  }

  // Terminals are placed over their pane's body, as in the main window.
  const panesArea = new PaneRects();
  const rects = $derived(panesArea.rects);
  $effect(() => {
    if (layout) void tick().then(() => panesArea.measure());
  });

  // The window's title names the session its active tab shows, and
  // follows it; the taskbar shows it.
  let product = $state("");
  appName().then((value) => (product = value));
  const activeName = $derived(
    activeTab === null
      ? ""
      : (layout?.labels?.[activeTab] ?? sessions[activeTab]?.record.name ?? ""),
  );
  $effect(() => {
    if (!activeName) return;
    const title = product ? `${activeName} - ${product}` : activeName;
    document.title = title;
    void getCurrentWindow()
      .setTitle(title)
      .catch(() => {});
  });

  const statusSession = $derived.by(() => {
    const size = activeTab === null ? undefined : sizes[activeTab];
    return activeTab !== null && size && activeName
      ? {
          name: activeName,
          connected: states[activeTab] === "connected",
          member: inGroup(activeTab),
          ...size,
        }
      : null;
  });

  function tabState(tab: TabId): TabInfo["state"] {
    if (sessions[tab]?.restored) return "disconnected";
    const state = states[tab] ?? "connecting";
    return state === "closed" ? "disconnected" : state;
  }

  /** Closes `tab`, first asking if its session is still live. */
  function closeTab(tab: TabId) {
    const shows = layout ? viewOf(layout, tab) : null;
    if (shows) {
      // A Files tab with transfers running or text not saved asks first.
      if (
        shows.view === "files" &&
        shows.subject &&
        (activeTransfers(shows.subject) > 0 || unsavedEdit(shows.subject))
      )
        closingFiles = { tab };
      else closeNow(tab);
      return;
    }
    if (!sessions[tab]) return;
    if (tabState(tab) !== "disconnected") {
      closing = tab;
      return;
    }
    closeNow(tab);
  }

  /** Closes `tab` and its session; the last one closes the window. */
  function closeNow(tab: TabId) {
    if (tabOrder.length <= 1) void closeSessionWindow();
    else void edit({ kind: "closeTab", tab });
  }

  function confirmClose() {
    const tab = closing;
    closing = null;
    if (tab !== null) closeNow(tab);
  }

  /** Opens the Files tab of the host of `record`'s session in this window
   * (#167), with a connection of its own: the page reads the workspace the
   * app has open (it is not told when the main window switches) and the
   * profiles first, as the tab needs them. Not once another workspace is
   * open, whose host of that id is another device (#518). */
  async function openFiles({ name, host, workspace }: SessionRecord) {
    if (host === null || workspace === null) return;
    try {
      const open = await currentWorkspace();
      if (open === null) {
        error = belongsElsewhere(name, workspace, null, " in the main window");
        return;
      }
      if (open.root !== workspace) {
        error = belongsElsewhere(
          name,
          workspace,
          open.root,
          " in the main window",
        );
        return;
      }
      if (open.root !== inventory.workspace?.root) setWorkspace(open);
      else inventory.workspace = open;
      refreshClosed();
    } catch (reason) {
      error = `Cannot read the workspace: ${reason}`;
      return;
    }
    void followProfiles();
    void refreshProfiles();
    // Asked for the keys as any tab opening: the terminal holding them would
    // otherwise pull the active pane back (followKeys) and hide the tab.
    await edit({ kind: "openView", view: "files", subject: host, workspace });
  }

  // The Files tab's question goes with the tab (#167).
  $effect(() => {
    if (closingFiles && !placement.has(closingFiles.tab)) closingFiles = null;
  });

  // A session that ends while its closing waits needs no confirmation.
  $effect(() => {
    if (closing !== null && tabState(closing) === "disconnected")
      confirmClose();
  });

  /** Moves `tab`'s session to another window: into the open session
   * window `into`, or a new one when null. */
  async function moveOut(
    tab: TabId,
    into: number | null,
    at: Point | null = null,
  ) {
    const terminal = terminals[tab];
    const place = placement.get(tab);
    const rect = place ? rects[place.pane] : undefined;
    if (!terminal || !rect || moving) return;
    moving = true;
    try {
      const given = await terminal.handOver();
      if (!given) return;
      try {
        const shown = await openSessionWindow(
          tab,
          given.id,
          given.snapshot,
          sessionWindowSize(rect),
          into,
          at,
        );
        if (shown) adopt(shown);
      } catch (reason) {
        await terminal.takeBack().catch(() => {});
        error = `The session could not move: ${reason}`;
      }
    } finally {
      moving = false;
    }
  }

  /** Tabs dragged out of this window (#209): the same moves. */
  const dragOut = new TabDragOut({
    refusal: (tab) =>
      moving
        ? "Not while another one is moving"
        : dragRefusal(
            sessions[tab] && { closed: !!sessions[tab].restored },
            terminals[tab],
          ),
    move: (tab, into, at) =>
      void (into === MAIN_WINDOW_ID ? dock(tab, at) : moveOut(tab, into, at)),
    say: (why) => (error = why),
  });
  followTabDrags();

  /** Returns `tab`'s session to a tab of the main window, with its
   * scrollback. */
  async function dock(tab: TabId, at: Point | null = null) {
    const terminal = terminals[tab];
    if (!terminal || moving) return;
    moving = true;
    try {
      const given = await terminal.handOver();
      if (!given) return;
      try {
        const shown = await dockSession(tab, given.id, given.snapshot, at);
        if (shown) adopt(shown);
      } catch (reason) {
        await terminal.takeBack().catch(() => {});
        error = `The session could not dock back: ${reason}`;
      }
    } finally {
      moving = false;
    }
  }

  /** Why Dock all back cannot happen now (a session that must stay), or
   * null. */
  function dockAllRefusal(): string | null {
    for (const tab of openTabs) {
      const terminal = terminals[tab];
      // (moveRefusal's null means it may move: not `??`.)
      const refusal = terminal ? terminal.moveRefusal() : "Not yet";
      if (refusal !== null)
        return `${sessions[tab]?.record.name ?? "A session"}: ${refusal}`;
    }
    return null;
  }

  /**
   * Dock all back (#85): every session goes back to the main window, in
   * order, and the window closes. With `partly`, those that cannot move
   * now stay (closing the window then asks about them); otherwise none
   * moves unless all can. Returns the tabs left here. A tab still closed
   * (#233) stays, and the window with it.
   */
  async function dockEvery(partly: boolean): Promise<TabId[]> {
    if (moving) return [...openTabs];
    if (!partly && dockAllRefusal() !== null) return [...openTabs];
    moving = true;
    const given: { tab: TabId; terminal: TerminalSession; docking: Docking }[] =
      [];
    /** Shows here again every session given up so far. */
    const takeBackAll = async () => {
      for (const each of given) await each.terminal.takeBack().catch(() => {});
    };
    try {
      for (const tab of openTabs) {
        const terminal = terminals[tab];
        if (!terminal || terminal.moveRefusal() !== null) continue;
        const handed = await terminal.handOver();
        if (handed)
          given.push({
            tab,
            terminal,
            docking: { tab, id: handed.id, snapshot: handed.snapshot },
          });
      }
      const left = openTabs.filter(
        (tab) => !given.some((each) => each.tab === tab),
      );
      if (given.length === 0 || (!partly && left.length > 0)) {
        await takeBackAll();
        return [...openTabs];
      }
      try {
        const shown = await dockAll(given.map((each) => each.docking));
        if (shown) adopt(shown);
        return left;
      } catch (reason) {
        await takeBackAll();
        error = `The sessions could not dock back: ${reason}`;
        return [...openTabs];
      }
    } finally {
      moving = false;
    }
  }

  /** Whether `tab` is in the multi-send group. */
  function inGroup(tab: TabId): boolean {
    return layout?.group.includes(tab) ?? false;
  }

  /** The group, as the snippet question names it. */
  function groupName(): string {
    return `the multi-send group (${layout?.groupSize ?? 0})`;
  }

  /** Adds `tab` to the multi-send group, or takes it out; a production
   * session joins once the user agrees, asked over its pane. */
  async function toggleGroup(tab: TabId) {
    const id = terminals[tab]?.sessionId() ?? null;
    if (!sessions[tab] || sessions[tab].restored || joining) return;
    if (inGroup(tab)) {
      await edit({ kind: "leaveGroup", tab }, undefined, false);
      return;
    }
    let production: TabId[] = [];
    try {
      // What applies to its pastes, as any window pasting to it sees it.
      const safety =
        id === null ? safetyOf(sessions[tab].record) : await sessionSafety(id);
      production = await joinConfirmations([{ tab, safety }]);
    } catch {
      return;
    }
    if (production.length > 0) {
      const agreed = await new Promise<boolean>((answer) => {
        joining = {
          tab,
          production: [sessions[tab]?.record.name ?? ""],
          answer,
        };
      });
      joining = null;
      requestKeys();
      if (!agreed || !sessions[tab]) return;
    }
    // The shell refuses a production join that was not confirmed (#123).
    let changed;
    try {
      changed = await editLayout({
        kind: "joinGroup",
        tab,
        confirmed: production.length > 0,
      });
    } catch (reason) {
      error = `Cannot add to the multi-send group: ${reason}`;
      return;
    }
    adopt(changed.layout);
  }

  /** This window's group pastes (#87): planned for every member wherever
   * it is, asked once over the tab pasted in, then each member's lines
   * through its own terminal. */
  const groupPaste = new GroupPaste({
    terminals,
    ready: (tab) => !!sessions[tab] && states[tab] === "connected",
    ask: async (tab, question) => {
      const send = await new Promise<boolean>((answer) => {
        groupPasteQuestion = { tab, ...question, answer };
      });
      groupPasteQuestion = null;
      requestKeys();
      return send;
    },
    withdraw: () => groupPasteQuestion?.answer(false),
    failed: (reason) => {
      error = `Cannot paste to the multi-send group: ${reason}`;
    },
  });
  // A group paste's question open since before the change closes (#123).
  $effect(() => {
    const revision = layout?.groupRevision;
    if (revision !== undefined)
      untrack(() => groupPaste.groupChanged(revision));
  });

  // The group's paste question is shown over the tab pasted in, and the
  // join question over the joining one: if that tab goes or is hidden,
  // nothing is pasted, and it does not join.
  $effect(() => {
    const question = groupPasteQuestion;
    if (question && !placement.get(question.tab)?.shown) question.answer(false);
  });
  $effect(() => {
    const question = joining;
    if (question && !placement.get(question.tab)?.shown) question.answer(false);
  });

  /** What this window holds about `tab`'s session that a move would lose. */
  function windowQuestionOf(tab: TabId): string | null {
    if (asking?.tab === tab)
      return "Not while the snippet's variables are asked";
    if (groupPasteQuestion?.tab === tab || joining?.tab === tab)
      return "Not while a question about the session is open";
    return null;
  }

  // The variables question is shown over its tab: hidden or closed, the
  // snippet is not sent.
  $effect(() => {
    if (asking && !placement.get(asking.tab)?.shown) asking = null;
  });

  /**
   * Sends the snippet `name`, from the main window's Snippets view, to
   * `tab`'s terminal (the one used last, #86): the shell fills it from the
   * session's host, the variables it lacks are asked over that pane, and
   * it goes through the terminal's own paste path (its confirmation and
   * line delay). `workspace`: the one whose snippet it is, by its root
   * (#518).
   */
  async function sendSnippet(
    workspace: WorkspaceRoot,
    tab: TabId,
    name: string,
    answers: Record<string, string> = {},
    // To the group or not, decided when it is first sent (#123).
    group: boolean = inGroup(tab),
  ) {
    const terminal = terminals[tab];
    const id = terminal?.sessionId() ?? null;
    if (!terminal || id === null || states[tab] !== "connected") {
      error = `Cannot send ${name}: the session is no longer connected.`;
      return;
    }
    // The keys go to its terminal at the end, unless moved meanwhile.
    const mark = keyMark();
    if (activeTab !== tab) await edit({ kind: "activate", tab });
    if (group) {
      await sendSnippetToGroup(workspace, name, answers, tab, mark);
      return;
    }
    let expansion;
    try {
      expansion = await expandSnippetForSession(workspace, id, name, answers);
    } catch (reason) {
      error = `Cannot send ${name}: ${reason}`;
      return;
    }
    if (expansion.kind === "missing") {
      asking = { tab, name, names: expansion.names, group: false, workspace };
      return;
    }
    if (expansion.kind === "steps") {
      // Run on this session alone, the device waited for (#23).
      const refused = await terminal.runSteps(workspace, name, answers);
      if (refused) error = `Cannot run ${name}: ${refused}.`;
      return;
    }
    const text = expansion.lines.map((line) => `${line}\n`).join("");
    if (!terminal.sendText(text)) {
      error = `Cannot send ${name}: the session is no longer connected.`;
      return;
    }
    requestKeys(mark);
  }

  /**
   * Sends the snippet `name` to every connected member of the multi-send
   * group, as sent from `tab` (#87): filled per member from its own host,
   * wherever it is; variables some member lacks are asked once, over this
   * pane. Then it takes the group's paste path.
   */
  async function sendSnippetToGroup(
    workspace: WorkspaceRoot,
    name: string,
    answers: Record<string, string>,
    tab: TabId,
    mark: number = keyMark(),
  ) {
    let receiving;
    let expansion;
    try {
      // Refused (called off) if the tab is no longer a member.
      receiving = await groupPaste.receiving(tab);
      expansion = await expandForMembers(
        workspace,
        name,
        receiving.members,
        answers,
      );
    } catch (reason) {
      error = `Cannot send ${name}: ${reason}`;
      return;
    }
    if (expansion.kind === "missing") {
      asking = { tab, name, names: expansion.names, group: true, workspace };
      return;
    }
    groupPaste.pasteEach(tab, receiving, expansion.texts);
    requestKeys(mark);
  }

  void onSnippetSend(
    ({ tab, workspace, name }) => void sendSnippet(workspace, tab, name),
  );
  // The shell asks every 2 s whether this page runs (#120): one that hangs
  // leaves it unanswered, and the main window offers to take its sessions
  // until it answers again.
  void onAnswerCheck(() => void sayAnswering().catch(() => {}));

  /** Asks the main window for something only it has, for `tab`'s session
   * (#86); it comes forward. */
  async function ask(
    tab: TabId,
    request: Parameters<typeof askMainWindow>[1],
  ): Promise<boolean> {
    try {
      await askMainWindow(tab, request);
      return true;
    } catch (reason) {
      error = String(reason);
      return false;
    }
  }

  // Closing the window (its Close button, Alt+F4, the taskbar): with a
  // session opening or connected, the user docks them back, closes them or
  // cancels (#88); otherwise it closes, with its closed sessions.
  void getCurrentWindow().onCloseRequested(async (event) => {
    event.preventDefault();
    if (closingWindow || moving) return;
    const live = sessionTabs.filter((tab) => tabState(tab) !== "disconnected");
    // Files tabs count too (#167): transfers running, text not saved.
    const { transfers, edits } = filesAtStake();
    if (live.length === 0 && transfers === 0 && edits === 0) {
      await closeSessionWindow();
      return;
    }
    tabMenu = null;
    palette = false;
    closingFiles = null;
    closingWindow = {
      live: live.map((tab) => sessions[tab]?.record.name ?? "A session"),
      production: live.some(
        (tab) =>
          sessions[tab] !== undefined &&
          safetyOf(sessions[tab].record).environment === "production",
      ),
      transfers,
      edits,
    };
  });

  /** Closing the window, its sessions docked back: this window's own
   * questions are dropped first (they would hold a session here); a
   * session that still cannot move stays, and the window says why. */
  async function closeByDocking() {
    closingWindow = null;
    asking = null;
    groupPasteQuestion?.answer(false);
    joining?.answer(false);
    closing = null;
    const mark = keyMark();
    await tick();
    const reasons = openTabs
      .map((tab) => {
        const terminal = terminals[tab];
        // (moveRefusal's null means it may move: not `??`.)
        const refusal = terminal ? terminal.moveRefusal() : "Not yet";
        return refusal === null
          ? null
          : `${sessions[tab]?.record.name ?? "A session"}: ${refusal}`;
      })
      .filter((reason) => reason !== null);
    const left = await dockEvery(true);
    if (left.length > 0) {
      const count = left.length === 1 ? "A session" : `${left.length} sessions`;
      error = `${count} could not dock back, so the window stays open. ${reasons.join("; ")}`;
      void edit({ kind: "activate", tab: left[0] }, undefined, false);
      requestKeys(mark);
    } else {
      // The window closes with its last session; one still showing a Files
      // tab (the user answered for it) is closed here (#167).
      void closeSessionWindow().catch((reason) => (error = String(reason)));
    }
  }

  /** Closing the window and every session in it. */
  function closeWithSessions() {
    closingWindow = null;
    void closeSessionWindow().catch((reason) => (error = String(reason)));
  }

  /** The active terminal's session, while connected: whose pins the button
   * bar shows (#107). */
  const buttonSession = $derived(
    activeTab !== null && states[activeTab] === "connected"
      ? (terminals[activeTab]?.sessionId() ?? null)
      : null,
  );

  /** The button bar is folded (#107). Kept for this run only: the labels of
   * session windows are numbered per run, so no preference can name one. */
  let barHidden = $state(false);

  /** The palette's snippets go to the active terminal, while connected. */
  const snippetTarget = $derived(
    activeTab !== null && states[activeTab] === "connected"
      ? (sessions[activeTab]?.record.name ?? null)
      : null,
  );

  // The workspace the palette finds hosts in follows changes on disk, as
  // the main window's does (a host just written is found and connected).
  void onWorkspaceChanged((changed) => {
    if (inventory.workspace?.root === changed.root) {
      inventory.workspace = changed;
      refreshClosed();
    }
  });

  /** Opens the palette with the workspace open now (read afresh: this
   * window is not told when the main window switches workspace). */
  async function openPalette(query = "") {
    try {
      const open = await currentWorkspace();
      if (open === null || open.root !== inventory.workspace?.root)
        setWorkspace(open);
      else inventory.workspace = open;
      refreshClosed();
    } catch (reason) {
      error = `Cannot read the workspace: ${reason}`;
      return;
    }
    paletteQuery = query;
    palette = true;
  }

  /**
   * Connects `host` from the palette into a new tab of this window's
   * active pane (#88), as the main window does: over telnet or serial at
   * once, else with its credential profile. A host whose credentials must
   * be asked is connected by the main window, which has the prompt; it
   * comes forward.
   */
  async function connectHost(host: Host) {
    // The palette's: the core refuses it once another one is open (#518).
    const workspace = workspaceHere();
    const mark = keyMark();
    let connection;
    try {
      const login = await hostLogin(workspace, host.id);
      if (login.kind === "unreadable") {
        error = `Cannot connect ${host.name}: ${login.reason}`;
        return;
      }
      connection = hostConnection(workspace, host, login);
    } catch {
      // The profiles cannot be read: the main window says so, and asks.
      connection = null;
    }
    if (!connection) {
      try {
        await connectFromMain(workspace, host.id);
      } catch (reason) {
        error = `Cannot connect ${host.name}: ${reason}`;
      }
      return;
    }
    const { target, title } = connection;
    const record: SessionRecord = {
      name: host.name,
      title,
      address: addressBesides(host, title),
      jumpHost: null,
      host: host.id,
      workspace,
      safety: hostSafety(host.id) ?? NO_SAFETY,
      role: hostRole(host.id),
      insecure: null,
    };
    connectedTo(workspace, host.id);
    askForKeys(mark);
    await edit(
      {
        kind: "openTab",
        saved: savedOf(target, host.name) ?? undefined,
        workspace,
      },
      (tab) => {
        sessions[tab] = {
          source: { kind: "target", target, name: host.name, title },
          record,
        };
      },
      false,
    );
    requestKeys(mark);
  }

  /** A session opened here: once it is open, its header shows what the app
   * recorded of it (its jump host, say), fetched once. */
  function fetchRecordOnce(tab: TabId) {
    const id = terminals[tab]?.sessionId() ?? null;
    if (id === null || recordsFetched.has(tab)) return;
    if (sessions[tab]?.source.kind !== "target") return;
    recordsFetched.add(tab);
    void sessionRecord(id).then((record) => {
      if (record && sessions[tab]) sessions[tab].record = record;
    });
  }

  /** What applies to a session's pastes and colours: its host's, as the
   * workspace now sets them (a host can become production while this window
   * is open), else as they were when it opened. */
  function safetyOf(record: SessionRecord): PasteSafety {
    const live =
      record.host !== null && record.workspace === inventory.workspace?.root
        ? hostSafety(record.host)
        : null;
    return live ?? record.safety ?? NO_SAFETY;
  }

  /** The moves offered for `tab`'s session. */
  function movesOf(tab: TabId): SessionMove[] {
    const several = openTabs.length > 1;
    return [
      {
        id: "dock",
        label: "Dock back",
        title: "Return this session to a tab of the main window",
        shortcut: "Ctrl+Shift+N",
        run: () => void dock(tab),
      },
      ...(several
        ? [
            {
              id: "dock-all",
              label: "Dock all back",
              title:
                closedTabs.length > 0
                  ? "Return every session of this window to the main window. Its closed tabs stay here"
                  : "Return every session of this window to the main window, and close it",
              refusal: dockAllRefusal,
              run: () => void dockEvery(false),
            },
          ]
        : []),
      ...windowMoves((into) => void moveOut(tab, into)),
    ];
  }

  /** Opens a second session like `original`'s (core session `id`) in a
   * new tab beside it, here. */
  function duplicate(original: TabId, id: number) {
    const session = sessions[original];
    if (!session) return;
    void edit({ kind: "openTabBeside", tab: original }, (tab) => {
      sessions[tab] = {
        source: { kind: "duplicate", of: id },
        record: session.record,
      };
    });
  }

  const handlers: PaneHandlers = {
    tab(tab) {
      const shows = layout ? viewOf(layout, tab) : null;
      if (shows) {
        const name = VIEWS[shows.view].title(shows.subject);
        return {
          view: shows.view,
          name,
          title: name,
          role: null,
          // A host's Files tab is coloured as its sessions are.
          environment:
            shows.view === "files" && shows.subject
              ? (hostSafety(shows.subject)?.environment ?? null)
              : null,
          state: "connected",
          member: false,
        };
      }
      const session = sessions[tab];
      if (!session) return null;
      return {
        view: null,
        name: layout?.labels?.[tab] ?? session.record.name,
        title: session.record.title,
        role: session.record.role,
        environment: safetyOf(session.record).environment,
        state: tabState(tab),
        member: inGroup(tab),
      };
    },
    activate: (tab) => {
      requestKeys();
      void edit({ kind: "activate", tab });
    },
    activatePane: (pane) => void edit({ kind: "activatePane", pane }),
    close: (tab) => closeTab(tab),
    move: (tab, pane, index) => {
      requestKeys();
      void edit({ kind: "moveTab", tab, pane, index });
    },
    dragOut: (tab, at) => dragOut.over(tab, at),
    dropOut: (tab, at) => void dragOut.drop(tab, at),
    newTab: () => {},
    refocus: () => requestKeys(),
    split: (pane, direction) => void edit({ kind: "split", pane, direction }),
    closePane: (pane) => void edit({ kind: "closePane", pane }),
    divider: (pane, direction, ratio) =>
      void edit(
        { kind: "setDivider", pane, direction, ratio },
        undefined,
        false,
      ),
    joinPane: () => {},
    menu: (tab, x, y) => {
      tabMenu = {
        x,
        y,
        entries: [
          ...(terminals[tab]?.actions() ?? []),
          {
            id: "close-tab",
            label: "Close tab",
            shortcut: "Ctrl+Shift+W",
            run: () => closeTab(tab),
          },
        ],
      };
    },
    body: (pane) => panesArea.body(pane),
  };

  /** The window's shortcuts, as the main window's for its tabs. */
  function shortcut(event: KeyboardEvent): (() => void) | null {
    if (!event.ctrlKey || event.altKey || event.metaKey) return null;
    const letter = (key: string) =>
      event.code === `Key${key}` ||
      event.key.toLowerCase() === key.toLowerCase();
    if (
      event.code === "Equal" ||
      event.code === "NumpadAdd" ||
      event.key === "+" ||
      event.key === "="
    )
      return () => void zoomFont("in");
    if (
      !event.shiftKey &&
      (event.code === "Minus" ||
        event.code === "NumpadSubtract" ||
        event.key === "-")
    )
      return () => void zoomFont("out");
    if (
      !event.shiftKey &&
      (event.code === "Digit0" || event.code === "Numpad0")
    )
      return () => void zoomFont("reset");
    if (
      closing !== null ||
      closingFiles !== null ||
      closingWindow !== null ||
      closingJumps.asked !== null ||
      palette
    )
      return null;
    const tab = activeTab;
    if (!event.shiftKey && letter("K")) return () => void openPalette();
    if (
      event.key === "Tab" ||
      event.key === "PageDown" ||
      event.key === "PageUp"
    ) {
      const forward =
        event.key === "PageDown" || (event.key === "Tab" && !event.shiftKey);
      if (event.key !== "Tab" && event.shiftKey) {
        return tab === null
          ? null
          : () =>
              void edit({ kind: "moveTabBy", tab, offset: forward ? 1 : -1 });
      }
      return () => void edit({ kind: forward ? "nextTab" : "previousTab" });
    }
    if (event.shiftKey && letter("W"))
      return tab === null ? null : () => closeTab(tab);
    if (event.shiftKey && letter("M"))
      return tab === null ? null : () => void toggleGroup(tab);
    // A refused dock says nothing (the menu entry gives the reason).
    if (event.shiftKey && letter("N"))
      return tab === null ? null : () => void dock(tab);
    return null;
  }

  // The window's shortcuts work with the terminal focused: caught first.
  function onkeydowncapture(event: KeyboardEvent) {
    const action = shortcut(event);
    if (!action) return;
    event.preventDefault();
    event.stopPropagation();
    action();
  }
</script>

<svelte:window {onkeydowncapture} />

<div class="window" data-session-window>
  <div class="area" bind:this={panesArea.area}>
    {#if layout}
      <PaneView
        node={layout.root}
        activePane={layout.activePane}
        several={panes.length > 1}
        {handlers}
        connects={false}
      />
      {#each Object.entries(sessions) as [key, session] (key)}
        {@const tab = Number(key)}
        {@const place = placement.get(tab)}
        {@const rect = place ? rects[place.pane] : undefined}
        {@const shown = !!place?.shown && rect !== undefined}
        {@const focused = shown && place?.pane === layout.activePane}
        {@const record = session.record}
        <div
          class="slot"
          data-tab={tab}
          data-pane={place?.pane}
          data-active={focused || undefined}
          hidden={!shown}
          style:left="{rect?.left ?? 0}px"
          style:top="{rect?.top ?? 0}px"
          style:width="{rect?.width ?? 0}px"
          style:height="{rect?.height ?? 0}px"
          onfocusin={() => {
            // While an edit is on its way `focused` may be out of date
            // (#141): sent anyway, so the last focus decides the pane.
            if (place && (!focused || (pendingEdits > 0 && !givingKeys())))
              void edit({ kind: "activate", tab }, undefined, false);
            void terminalUsed(tab);
          }}
        >
          {#if session.restored}
            <ClosedTab
              name={record.name}
              address={record.address}
              environment={safetyOf(record).environment}
              production={session.restored.production}
              {focused}
              onconnect={(production) =>
                void connectClosed([tab], { tab, production })}
            />
          {:else}
            <TerminalSession
              bind:this={terminals[tab]}
              onsnippets={() => {
                void edit({ kind: "activate", tab }, undefined, false);
                void openPalette(">");
              }}
              source={session.source}
              {tab}
              groupSize={inGroup(tab) ? layout.groupSize : null}
              ontogglegroup={() => void toggleGroup(tab)}
              onendgroup={() =>
                void edit({ kind: "endGroup" }, undefined, false)}
              ongrouppaste={(text, key) => groupPaste.paste(tab, text, key)}
              title={record.title}
              address={record.address}
              jumpHost={record.jumpHost}
              workspace={record.workspace}
              role={record.role}
              safety={safetyOf(record)}
              name={record.name}
              {shown}
              {focused}
              {focusRequest}
              onsize={(next) => (sizes[tab] = next)}
              onstate={(next) => {
                states[tab] = next.state;
                fetchRecordOnce(tab);
              }}
              ondismiss={() => closeTab(tab)}
              onduplicate={(id) => duplicate(tab, id)}
              ondetails={record.host === null
                ? undefined
                : () => void ask(tab, { kind: "details" })}
              onfiles={record.host === null
                ? undefined
                : () => void openFiles(record)}
              onpasswordlogin={record.host === null
                ? undefined
                : async (reason) => {
                    // The main window asks for the password; this tab goes.
                    if (await ask(tab, { kind: "passwordLogin", reason }))
                      closeNow(tab);
                  }}
              onsystemssh={record.host === null
                ? undefined
                : async () => {
                    // The main window opens the system ssh tab (#129); this
                    // failed tab goes.
                    if (await ask(tab, { kind: "systemSsh" })) closeNow(tab);
                  }}
              moves={movesOf(tab)}
              windowQuestion={windowQuestionOf(tab)}
            />
          {/if}
          {#if groupPasteQuestion?.tab === tab}
            {@const question = groupPasteQuestion}
            <PasteConfirm
              text={question.text}
              lineCount={question.lineCount}
              target={record.name}
              environment={question.environment}
              lineDelayMs={0}
              members={question.members}
              controls={question.controls}
              controlLines={question.controlLines}
              controlLineCount={question.controlLineCount}
              markerRemoved={question.markerRemoved}
              guarded={question.guarded}
              onsend={() => question.answer(true)}
              oncancel={() => question.answer(false)}
            />
          {/if}
          {#if asking?.tab === tab}
            {@const { name: snippet, names, group, workspace } = asking}
            <SnippetVariables
              {snippet}
              target={group ? groupName() : record.name}
              environment={safetyOf(record).environment}
              {names}
              onsend={(answers) => {
                const send = { snippet, tab, group, workspace };
                asking = null;
                requestKeys();
                void sendSnippet(
                  send.workspace,
                  send.tab,
                  send.snippet,
                  answers,
                  send.group,
                );
              }}
              oncancel={() => {
                asking = null;
                requestKeys();
              }}
            />
          {/if}
        </div>
      {/each}
      {#each viewTabs as item (item.tab)}
        {@const place = placement.get(item.tab)}
        {@const rect = place ? rects[place.pane] : undefined}
        <div
          class="slot view"
          data-tab={item.tab}
          data-pane={place?.pane}
          data-view-slot={item.view}
          data-view-active={(place?.shown &&
            place.pane === layout.activePane) ||
            undefined}
          hidden={!place?.shown || rect === undefined}
          style:left="{rect?.left ?? 0}px"
          style:top="{rect?.top ?? 0}px"
          style:width="{rect?.width ?? 0}px"
          style:height="{rect?.height ?? 0}px"
          onfocusin={() => {
            if (
              place &&
              (place.pane !== layout?.activePane ||
                (pendingEdits > 0 && !givingKeys()))
            )
              void edit(
                { kind: "activatePane", pane: place.pane },
                undefined,
                false,
              );
          }}
        >
          {#if item.view === "files" && item.subject && inventory.workspace}
            <Lazy load={views.loadFilesTab} props={{ host: item.subject }} />
          {/if}
        </div>
      {/each}
      {#if closingFiles}
        {@const question = closingFiles}
        {@const about = filesHost(question.tab)}
        {@const pane = placement.get(question.tab)?.pane}
        {@const rect = pane === undefined ? undefined : rects[pane]}
        <div
          class="question"
          data-pane-dialog={pane}
          style:left={rect ? `${rect.left}px` : "0"}
          style:top={rect ? `${rect.top}px` : "0"}
          style:width={rect ? `${rect.width}px` : "100%"}
          style:height={rect ? `${rect.height}px` : "100%"}
        >
          <ConfirmClose
            name={VIEWS.files.title(about)}
            state="connected"
            environment={hostSafety(about)?.environment ?? null}
            files
            transfers={activeTransfers(about)}
            unsaved={unsavedEdit(about)}
            onclose={() => {
              // Read before clearing: `question` follows `closingFiles`.
              const tab = question.tab;
              closingFiles = null;
              closeNow(tab);
            }}
            oncancel={() => {
              closingFiles = null;
              requestKeys();
            }}
          />
        </div>
      {/if}
      {#if joining}
        {@const question = joining}
        {@const pane = placement.get(question.tab)?.pane}
        {@const rect = pane === undefined ? undefined : rects[pane]}
        <div
          class="question"
          data-pane-dialog={pane}
          style:left={rect ? `${rect.left}px` : "0"}
          style:top={rect ? `${rect.top}px` : "0"}
          style:width={rect ? `${rect.width}px` : "100%"}
          style:height={rect ? `${rect.height}px` : "100%"}
        >
          <ConfirmJoin
            production={question.production}
            joining={1}
            onjoin={() => question.answer(true)}
            oncancel={() => question.answer(false)}
          />
        </div>
      {/if}
      {#if closing !== null && sessions[closing]}
        {@const tab = closing}
        {@const state = tabState(tab)}
        {@const pane = placement.get(tab)?.pane}
        {@const rect = pane === undefined ? undefined : rects[pane]}
        <div
          class="question"
          data-pane-dialog={pane}
          style:left={rect ? `${rect.left}px` : "0"}
          style:top={rect ? `${rect.top}px` : "0"}
          style:width={rect ? `${rect.width}px` : "100%"}
          style:height={rect ? `${rect.height}px` : "100%"}
        >
          <ConfirmClose
            name={sessions[tab].record.name}
            state={state === "disconnected" ? "connected" : state}
            environment={safetyOf(sessions[tab].record).environment}
            onclose={confirmClose}
            oncancel={() => {
              closing = null;
              requestKeys();
            }}
          />
        </div>
      {/if}
    {:else}
      <div class="frame" data-window-bar data-tauri-drag-region="deep"></div>
    {/if}
    {#if error}
      <p class="note" role="alert" data-session-window-error>{error}</p>
    {/if}
  </div>
  <!-- A row of its own, not over the panes: in a small window it would cover
       the button of a closed tab. -->
  <RestoreBar
    row
    offer={null}
    closed={closedTabs.length}
    reconnectable={closedTabs.filter(
      (tab) => !sessions[tab]?.restored?.production,
    ).length}
    onconnectall={() => void connectClosed(closedTabs, null)}
  />
  <ButtonBar
    source={buttonSession === null ? null : { session: buttonSession }}
    hidden={barHidden}
    onhidden={(hidden) => (barHidden = hidden)}
    onsend={async (name) => {
      // The bar shows only what the session's own workspace pins.
      const workspace =
        activeTab === null ? null : sessions[activeTab]?.record.workspace;
      if (activeTab !== null && workspace)
        await sendSnippet(workspace, activeTab, name);
    }}
    onkeys={(mark) => {
      if (!asking) requestKeys(mark);
    }}
  />
  <StatusLine
    vault={null}
    session={statusSession}
    {layout}
    onedit={(change) => void edit(change, undefined, false)}
  />
</div>

{#if palette}
  <CommandPalette
    initial={paletteQuery}
    onconnect={(host) => void connectHost(host)}
    onsnippet={(name) => {
      if (activeTab !== null)
        void sendSnippet(workspaceHere(), activeTab, name);
    }}
    target={snippetTarget}
    actions={activeTab !== null && sessions[activeTab]
      ? sessionPaletteActions(
          terminals[activeTab]?.actions(true) ?? [],
          sessions[activeTab].record.name,
        )
      : []}
    reveals={false}
    onclose={() => {
      palette = false;
      requestKeys();
    }}
  />
{/if}

<ConfirmCloseJumps ondone={() => requestKeys()} />

{#if closingWindow}
  {@const question = closingWindow}
  <ConfirmCloseWindow
    live={question.live}
    production={question.production}
    transfers={question.transfers}
    edits={question.edits}
    ondock={() => void closeByDocking()}
    onclosesessions={closeWithSessions}
    oncancel={() => {
      closingWindow = null;
      requestKeys();
    }}
  />
{/if}

{#if tabMenu}
  <SessionMenu
    entries={tabMenu.entries}
    x={tabMenu.x}
    y={tabMenu.y}
    onclose={() => {
      tabMenu = null;
      requestKeys();
    }}
  />
{/if}

<style>
  .window {
    position: fixed;
    inset: 0;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto;
    background: var(--bg);
  }

  .area {
    position: relative;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }

  .area > :global(.pane),
  .area > :global(.split) {
    flex: 1 1 0;
  }

  .frame {
    min-height: 38px;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }

  /* Placed over its pane's body (see PaneRects). */
  .slot {
    position: absolute;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  .slot.view {
    background: var(--bg);
  }

  /* A question about one pane's tab, over that pane's body only (#74). */
  .question {
    position: absolute;
    z-index: 5;
    min-width: 0;
    min-height: 0;
  }

  .note {
    position: absolute;
    left: var(--space-4);
    right: var(--space-4);
    bottom: var(--space-4);
    margin: 0;
    padding: var(--space-2) var(--space-3);
    color: var(--text);
    background: var(--surface-raised);
    border: 1px solid var(--danger);
    border-radius: var(--radius-md);
  }
</style>
