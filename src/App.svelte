<script lang="ts">
  import { quickAddress } from "./lib/address.svelte";
  import { tick, untrack } from "svelte";
  import FileText from "@lucide/svelte/icons/file-text";
  import ListFilter from "@lucide/svelte/icons/list-filter";
  import Calculator from "@lucide/svelte/icons/calculator";
  import EthernetPort from "@lucide/svelte/icons/ethernet-port";
  import FolderOpen from "@lucide/svelte/icons/folder-open";
  import FolderPlus from "@lucide/svelte/icons/folder-plus";
  import Lock from "@lucide/svelte/icons/lock";
  import LockOpen from "@lucide/svelte/icons/lock-open";
  import PanelLeft from "@lucide/svelte/icons/panel-left";
  import Radar from "@lucide/svelte/icons/radar";
  import Route from "@lucide/svelte/icons/route";
  import ServerPlus from "@lucide/svelte/icons/server-plus";
  import SquareTerminal from "@lucide/svelte/icons/square-terminal";
  import Unlink from "@lucide/svelte/icons/unlink";
  import X from "@lucide/svelte/icons/x";
  import ActivityRail, {
    SIDE_VIEW_ICONS,
    SIDE_VIEWS,
  } from "./lib/ActivityRail.svelte";
  import CommandPalette, {
    type PaletteAction,
  } from "./lib/CommandPalette.svelte";
  import ConfirmClose from "./lib/ConfirmClose.svelte";
  import ConfirmJoin from "./lib/ConfirmJoin.svelte";
  import PasteConfirm, { type PasteMember } from "./lib/PasteConfirm.svelte";
  import ConfirmLostComments from "./lib/ConfirmLostComments.svelte";
  import {
    commentQuestions,
    letNoneGo,
    lostComments,
    lostWords,
  } from "./lib/lostComments.svelte";
  import ConfirmSwitch from "./lib/ConfirmSwitch.svelte";
  import ConfirmOpenFolder from "./lib/ConfirmOpenFolder.svelte";
  import ConfirmOpenLayout from "./lib/ConfirmOpenLayout.svelte";
  import ConfirmQuit from "./lib/ConfirmQuit.svelte";
  import ConfirmUnsaved from "./lib/ConfirmUnsaved.svelte";
  import {
    following,
    hostsWithUnsaved,
    question as unsavedQuestion,
    revertAll,
    settleUnsaved,
  } from "./lib/hostDrafts.svelte";
  import {
    settleUnsavedSnippets,
    snippetsWithUnsaved,
  } from "./lib/snippetDrafts.svelte";
  import {
    activeTransfers,
    unsavedEdit,
    unsavedEdits,
  } from "./lib/fileTransfers.svelte";
  import { addressBesides, hostConnection } from "./lib/hostConnect";
  import { hostSavesDone } from "./lib/hostSaves";
  import { folderEntries, hostEntries, severalEntries } from "./lib/itemMenus";
  import {
    itemPaletteActions,
    sessionPaletteActions,
    themePaletteActions,
  } from "./lib/paletteActions";
  import { connectedTo } from "./lib/recentHosts";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import CredentialsPrompt from "./lib/CredentialsPrompt.svelte";
  import AddressCheck from "./lib/AddressCheck.svelte";
  import FolderApprovalNotice from "./lib/FolderApprovalNotice.svelte";
  import LoginsWaitingNotice from "./lib/LoginsWaitingNotice.svelte";
  import CredentialsView from "./lib/CredentialsView.svelte";
  import Dialog from "./lib/Dialog.svelte";
  import DetailsSheet from "./lib/DetailsSheet.svelte";
  import HostEditor from "./lib/HostEditor.svelte";
  import SnippetEditor from "./lib/SnippetEditor.svelte";
  import HighlightRules from "./lib/HighlightRules.svelte";
  import HostsView from "./lib/HostsView.svelte";
  import PaneView, {
    type PaneHandlers,
    type TabInfo,
  } from "./lib/PaneView.svelte";
  import Lazy from "./lib/Lazy.svelte";
  import * as views from "./lib/viewLoaders";
  import PanelResizer from "./lib/PanelResizer.svelte";
  import { PaneRects, sessionWindowSize } from "./lib/paneRects.svelte";
  import {
    sessionWindows,
    trackSessionWindows,
    windowMoves,
  } from "./lib/sessionWindows.svelte";
  import BackupsView from "./lib/BackupsView.svelte";
  import {
    EDIT_HOST_SHORTCUT,
    openRunTab,
    setViewOpener,
    VIEWS,
    openSettings,
  } from "./lib/views";
  import {
    closeDetachedWindows,
    closeMainWindow,
    closeWorkspaceSessionsElsewhere,
    liveInSessionWindows,
    filesInSessionWindows,
    closeSessionWindowFiles,
    onBackUpHost,
    onDockConfigs,
    onDockRun,
    MAIN_WINDOW_ID,
    onMainWindowRequest,
    onClosedArrived,
    onSessionArrived,
    onSessionWindowAnswering,
    onSnippetTarget,
    openSessionWindow,
    sendSnippetTo,
    snippetTarget as readSnippetTarget,
    takeBackSessions,
    terminalUsed,
    type NotAnswering,
    type Point,
    type SnippetTarget,
  } from "./lib/windows";
  import {
    dragRefusal,
    dropPlace,
    followTabDrags,
    TabDragOut,
  } from "./lib/tabDrag.svelte";
  import { refreshPython } from "./lib/python.svelte";
  import QuickConnect from "./lib/QuickConnect.svelte";
  import SnippetsView from "./lib/SnippetsView.svelte";
  import SnippetVariables from "./lib/SnippetVariables.svelte";
  import TerminalSession from "./lib/TerminalSession.svelte";
  import SessionMenu, { type SessionAction } from "./lib/SessionMenu.svelte";
  import StatusLine from "./lib/StatusLine.svelte";
  import ConfirmCloseJumps from "./lib/ConfirmCloseJumps.svelte";
  import { askToCloseJumps, closingJumps } from "./lib/jumps.svelte";
  import ButtonBar from "./lib/ButtonBar.svelte";
  import CommandBar, { type Reach } from "./lib/CommandBar.svelte";
  import {
    commandWindow,
    type CommandTarget,
  } from "./lib/commandWindow.svelte";
  import { jumpHostOf, throughJumpHost } from "./lib/ways";
  import UnlockVault from "./lib/UnlockVault.svelte";
  import VaultUnlockCard from "./lib/VaultUnlockCard.svelte";
  import { followUserInput } from "./lib/userInput";
  import UpdateNotice from "./lib/UpdateNotice.svelte";
  import DataNotice from "./lib/DataNotice.svelte";
  import VaultNotice from "./lib/VaultNotice.svelte";
  import BottomNotices from "./lib/BottomNotices.svelte";
  import JobNotice from "./lib/JobNotice.svelte";
  import AgentRequestNotice from "./lib/AgentRequestNotice.svelte";
  import SecretLookupsNotice from "./lib/SecretLookupsNotice.svelte";
  import AgentQuestionCard from "./lib/AgentQuestionCard.svelte";
  import ScriptSessionCards from "./lib/ScriptSessionCards.svelte";
  import { startUpdates, updateRuleIs } from "./lib/updates.svelte";
  import { followPolicy, policy, policyRule } from "./lib/policy.svelte";
  import PolicyNotice from "./lib/PolicyNotice.svelte";
  import { lockVault, vaultStatus } from "./lib/vault";
  import WorkspacesDialog from "./lib/WorkspacesDialog.svelte";
  import TftpPanel from "./lib/TftpPanel.svelte";
  import FtpPanel from "./lib/FtpPanel.svelte";
  import SftpPanel from "./lib/SftpPanel.svelte";
  import Server from "@lucide/svelte/icons/server";
  import Welcome from "./lib/Welcome.svelte";
  import JobsSideView from "./lib/JobsSideView.svelte";
  import { stepTitle } from "./lib/jobs";
  import {
    liveJob,
    runningCount,
    startLiveJobs,
    type LiveJob,
  } from "./lib/jobs.svelte";
  import { forgetClosedDrafts, jobDrafts } from "./lib/jobTabs.svelte";
  import {
    failedEditReason,
    failedEdits,
    hostRole,
    hostSafety,
    inventory,
    newFolder,
    newHost,
    saveQuickHost,
    onHostsMoved,
    jobTargetLabel,
    openBackup,
    openConfigHistory,
    openCsvImport,
    openDetails,
    openFiles,
    openNornirImport,
    openSessionImport,
    openSshConfigImport,
    select,
    selectedFolder,
    connectEach,
    exportHosts,
    newFilter,
    selectedHost,
    setWorkspace,
    targetFolder,
    trackFilterView,
    workspaceChanged,
    workspaceHere,
    type Item,
    type SessionTool,
  } from "./lib/inventory.svelte";
  import {
    acceptLoginAddress,
    hostLogin,
    withheldText,
    type AddressChange,
  } from "./lib/credentials";
  import { trackHighlightRules } from "./lib/highlight.svelte";
  import {
    NO_WORKSPACE,
    belongsElsewhere,
    type WorkspaceRoot,
  } from "./lib/madeFor";
  import { openTool } from "./lib/probes.svelte";
  import {
    leftBehind,
    openForms,
    asksOverItsForm,
    unsavedFormIn,
    unsavedForms,
    unsavedFormsInTabs,
  } from "./lib/leftBehind.svelte";
  import { leftFieldsSaved, unsavedDescriptions } from "./lib/leftFields";
  import LeftBehindNotice from "./lib/LeftBehindNotice.svelte";
  import {
    followProfiles,
    forgetProfiles,
    profiles,
    refreshProfiles,
  } from "./lib/profiles.svelte";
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
    type ShownSession,
  } from "./lib/groupPaste";
  import {
    changePreferences,
    fontStack,
    SETTINGS_SECTIONS,
    showTheme,
    loadPreferences,
    loadReservedKeys,
    reservedKeys,
    PANEL_WIDTHS,
    preferences,
    preferencesSaved,
    zoomFont,
    type SideView,
  } from "./lib/preferences.svelte";
  import {
    appName,
    type ConnectTarget,
    type QuickConnectTarget,
    type SerialParameters,
    type SessionSource,
    type SessionState,
  } from "./lib/session";
  import { refreshShells, shellList } from "./lib/localShells.svelte";
  import {
    connectRestored,
    deleteLayoutNamed,
    dismissLayoutOffer,
    editLayout,
    layoutNames,
    layoutOffer,
    openLayoutWindows,
    readLayout,
    panesOf,
    resetLayout,
    restoreLayout,
    saveLayoutNamed,
    type Layout,
    type LayoutEdit,
    type LayoutNode,
    type LayoutSource,
    type OfferedLayout,
    type PaneId,
    type OwnButton,
    type RestoredTab,
    type SavedTab,
    type TabId,
    type ViewRef,
    viewOf,
  } from "./lib/layout";
  import ClosedTab from "./lib/ClosedTab.svelte";
  import { closedTarget, movedTab, savedOf } from "./lib/closedTabs";
  import { TabMarks } from "./lib/tabMarks.svelte";
  import RestoreBar from "./lib/RestoreBar.svelte";
  import SaveLayout from "./lib/SaveLayout.svelte";
  import Save from "@lucide/svelte/icons/save";
  import LayoutPanelTop from "@lucide/svelte/icons/layout-panel-top";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import {
    askForKeys,
    giveToWaitingCard,
    givingKeys,
    keyMark,
    keysAsked,
    keysNow,
  } from "./lib/keys";
  import {
    activeKeys,
    bindingOf,
    mappedKey,
    markRawKey,
    typedLetter,
  } from "./lib/keyBindings";
  import {
    armedStep,
    dispatchMapped,
    stillArmed,
    typingElsewhere,
  } from "./lib/keymapDispatch";
  import {
    allHosts,
    expandSnippet,
    findHost,
    folderKind,
    onWorkspaceChanged,
    openWorkspace,
    resolveSettings,
    type EffectiveSettings,
    restoreWorkspace,
    type Environment,
    type Host,
    type PasteSafety,
    type Protocol,
    type Role,
    type WorkspaceView,
  } from "./lib/workspace";
  import { addRecorded, type Recorded } from "./lib/recordedSnippets";

  /** What the active pane shows when it shows no session. */
  type View =
    | { kind: "quick" }
    | {
        kind: "prompt";
        /** The workspace the host is in, by its root (#518). */
        workspace: WorkspaceRoot;
        host: Host;
        /** The protocol the user chose; null: the host's own. */
        protocol: Protocol | null;
        missingProfile: string | null;
        /** What to say of a profile that is stored and not used now. */
        withheld?: string;
        /** Why the host's profile could not log in, and its username. */
        fallback?: { reason: string; username: string };
      }
    | {
        /** Its stored password would go to a new address (#93): asked
         * in the pane before anything is sent. */
        kind: "moved";
        workspace: WorkspaceRoot;
        host: Host;
        protocol: Protocol | null;
        changes: AddressChange[];
      };

  /** A tab's session with its terminal, shown or kept running out of sight. */
  interface OpenSession {
    source: SessionSource;
    /** The tab's label: the host's name, address or serial port. */
    name: string;
    /** Shown in the session's header, such as `user@host:port`. */
    title: string;
    /** The host's address, shown beside the title; null: none. */
    address: string | null;
    /** The jump host it goes through, once known; null: none. */
    jumpHost: string | null;
    /** The inventory host it connects to, if any (for its role). */
    hostId: string | null;
    /**
     * The root of the workspace that host is in; null for quick connect.
     * Host ids only mean something in their own workspace, so a session
     * kept open after switching to another uses what it opened with.
     */
    workspace: WorkspaceRoot | null;
    /**
     * The host's environment and paste line delay when the session was
     * opened; kept for when the host is no longer in the open workspace.
     */
    safety: PasteSafety;
    /** The host's role when the session was opened, kept likewise. */
    role: Role | null;
    /** The host and username, when logging in with a profile. */
    profileLogin?: { host: Host; username: string };
    /**
     * A tab brought back by a restored layout (#104), not connected: it
     * shows its closed bar until the user connects it. Whether its host is
     * production is the core's word. `workspace`: the one whose layout it
     * is of, by its root.
     */
    restored?: {
      production: boolean;
      workspace: WorkspaceRoot;
      /** What it is kept as, by its host's id now. */
      saved: SavedTab;
    };
  }

  let name = $state("");
  let view = $state<View>({ kind: "quick" });
  /** The tabs and panes, as the core keeps them; null until it answers. */
  let layout = $state<Layout | null>(null);
  /** Each tab's session, by tab id. */
  let sessions = $state<Record<TabId, OpenSession>>({});
  /** Each tab's session state, as its terminal reports it. */
  let states = $state<Record<TabId, SessionState["state"]>>({});
  /** Each tab's terminal size, for the status line. */
  let sizes = $state<Record<TabId, { cols: number; rows: number }>>({});
  /** The tab whose context menu is open, with its entries. */
  let tabMenu = $state<{
    x: number;
    y: number;
    entries: SessionAction[];
  } | null>(null);
  /** Raised when a tab is clicked, so that its terminal takes the keys. */
  let focusRequest = $state(0);
  /**
   * Asks that the active terminal take the keys (#141): at once, or with
   * `mark` (`keyMark()` taken when the user acted, before an await) only
   * if the keyboard has not moved since.
   */
  function requestKeys(mark?: number) {
    askForKeys(mark);
    focusRequest += 1;
  }
  /** The tab whose closing waits for the user's confirmation. */
  let closing = $state<TabId | null>(null);
  /** A Files tab whose closing would cancel its transfers, waiting for
   * the user's confirmation (#106). */
  let closingFiles = $state<{ tab: TabId } | null>(null);

  /** A tab with a form that is not saved, waiting for the user's answer;
   * `form` names it, `root` is the workspace it is for. */
  let closingForm = $state<{
    tab: TabId;
    view: string;
    form: string;
    root: string | null;
  } | null>(null);
  /** What had the keyboard last in each view that has such a form. The button
   * or the menu that closes the tab takes it before anything is asked. */
  const formKeys = new Map<string, HTMLElement>();
  /** Each tab's terminal, for sending snippets to it. */
  const terminals: Record<TabId, TerminalSession | null> = {};
  /** Whether the workspace switcher is open. */
  let switcher = $state(false);
  /** Whether the TFTP panel is open (#137). */
  let tftpPanel = $state(false);
  /** Whether the SFTP panel is open (#137). */
  let sftpPanel = $state(false);
  /** Whether the FTP panel is open (#137). */
  let ftpPanel = $state(false);
  /**
   * "Send the next key as it is" (#101) is armed for this tab: the next key
   * that is not a modifier goes to its session as xterm.js sends it. Ends
   * with that key, the same key again, a click, the window losing focus,
   * another tab, a dialog or a session that is no longer connected.
   */
  let nextKey = $state<TabId | null>(null);
  /** A switch waiting for the user to keep or close the open sessions. */
  let switching = $state<{
    from: string;
    live: number;
    /** How many of them are in session windows (#88). */
    elsewhere: number;
    /** Transfers the Files tabs have running or waiting (#106). */
    transfers: number;
    /** Files tabs with edited text not saved (#167). */
    edits: number;
    /** The forms with something typed that is not saved. */
    forms: string[];
    decide: (choice: "keep" | "close" | "cancel") => void;
  } | null>(null);
  /** Counts the workspaces chosen: a folder looked at for one is opened
   * only if none was chosen since. */
  let chosenLast = 0;
  /** A folder of other things waiting for the user's yes before it
   * becomes a workspace (#131). */
  let adopting = $state<{
    path: string;
    decide: (open: boolean) => void;
  } | null>(null);
  /** A snippet waiting for the user to give its variables a value;
   * `group`: sent to the multi-send group (decided when it was sent: the
   * tab joining or leaving meanwhile does not change it, #123). */
  let asking = $state<{
    tab: TabId;
    name: string;
    names: string[];
    group: boolean;
    /** The workspace whose snippet it is, by its root (#518). */
    workspace: WorkspaceRoot;
  } | null>(null);
  /** Tabs waiting for the user's yes before joining the group (#36). */
  let joining = $state<{
    /** The pane the question covers: the tab's, or the pane joining. */
    pane: PaneId | null;
    production: string[];
    count: number;
    answer: (join: boolean) => void;
  } | null>(null);
  /** A paste to the multi-send group waiting for the user's yes (#36). */
  let groupPasteQuestion = $state<{
    /** The tab pasted in, over whose terminal the question is shown. */
    tab: TabId;
    text: string;
    lineCount: number;
    environment: Environment | null;
    members: PasteMember[];
    /** The group's members, or the sessions shown (#119). */
    scope: "group" | "shown";
    controls: boolean;
    controlLines: ShownControlLine[];
    controlLineCount: number;
    markerRemoved: boolean;
    guarded: GuardedLine[];
    answer: (send: boolean) => void;
  } | null>(null);

  // The group's paste question is shown over the tab pasted in: if that
  // tab goes or is hidden, the paste is cancelled (nothing waits on it).
  $effect(() => {
    const question = groupPasteQuestion;
    if (question && !placement.get(question.tab)?.shown) {
      question.answer(false);
    }
  });

  // The variables question is shown over its tab too: hidden or closed,
  // the snippet is not sent.
  $effect(() => {
    if (asking && !placement.get(asking.tab)?.shown) asking = null;
  });

  const panes = $derived(layout ? panesOf(layout.root) : []);
  const activePane = $derived(
    panes.find((pane) => pane.id === layout?.activePane) ?? null,
  );
  /** The tab snippets are sent to: the active pane's, if connected. */
  const snippetTab = $derived.by(() => {
    const tab = activePane?.active ?? null;
    return tab !== null && sessions[tab] && states[tab] === "connected"
      ? tab
      : null;
  });
  /** The active pane's session, as the status line shows it. */
  const statusSession = $derived.by(() => {
    const tab = activePane?.active ?? null;
    const session = tab === null ? undefined : sessions[tab];
    const size = tab === null ? undefined : sizes[tab];
    return tab !== null && session && size
      ? {
          name: session.name,
          connected: states[tab] === "connected",
          member: inGroup(tab),
          ...size,
        }
      : null;
  });
  /**
   * The terminal used last (#86), when it is in a session window: the
   * Snippets view and the palette send there instead.
   */
  let usedElsewhere = $state<SnippetTarget | null>(null);
  const elsewhere = $derived(
    usedElsewhere && usedElsewhere.window !== MAIN_WINDOW_ID
      ? usedElsewhere
      : null,
  );
  void readSnippetTarget().then(
    (target) => (usedElsewhere = target),
    () => {},
  );
  void onSnippetTarget((target) => (usedElsewhere = target));
  /** That tab's name, as the snippet panel and palette show it. */
  const snippetTarget = $derived(
    elsewhere
      ? elsewhere.member
        ? groupName()
        : elsewhere.name
      : snippetTab === null
        ? null
        : inGroup(snippetTab)
          ? groupName()
          : sessions[snippetTab].name,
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

  // Sessions do not outlive the interface, so neither do its tabs.
  resetLayout().then(adopt);

  /** Shows `next` unless a newer layout is already shown. */
  function adopt(next: Layout) {
    if (layout === null || next.revision > layout.revision) layout = next;
  }

  /** Layout edits sent and not answered yet: until then, the layout shown
   * may not say yet which pane a focus just activated. */
  let pendingEdits = 0;

  /**
   * Edits the layout; `prepare` is given the created tab or pane before the
   * new layout is shown (to give a new tab its session). Edits naming a tab
   * or pane that is already gone (a race with closing it) do nothing.
   * `ask`: the edit is the user's, so the terminal it makes active takes
   * the keys once it is shown, unless the keyboard moves meanwhile (#141);
   * false for edits that only follow where the keys already are, or that
   * the user did not make at that instant.
   */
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
    forgetClosedTabs();
  }

  /**
   * The active pane follows the keyboard (#141): once every edit is
   * answered, if the keys are in a tab that is not the active pane's shown
   * one (put there while an answer was on its way, or by a click on a
   * terminal that had them already) and no terminal was asked to take them
   * since, that tab is made active, without taking the keys anywhere.
   */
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

  /** The host editor on the selected host (what Edit host opens). */
  const HOST_EDITOR: ViewRef = { view: "host", subject: null };

  /** Shows `view` in a tab (its own if open). */
  function openViewTab(view: ViewRef) {
    requestKeys();
    void edit({
      kind: "openView",
      view: view.view,
      subject: view.subject,
      workspace: inventory.workspace?.root ?? null,
    });
  }
  setViewOpener(openViewTab);

  /** A session's recording stopped (#162): its steps open in a snippet
   * tab as a new snippet, unsaved until the user saves it. */
  function showRecorded(recorded: Recorded) {
    openViewTab({ view: "snippet", subject: addRecorded(recorded) });
  }

  // A host renamed or moved (#99): the sessions to it and its tabs follow
  // it to its new id.
  $effect(() =>
    onHostsMoved((moves, root) => {
      untrack(() => {
        const shown = inventory.workspace;
        const tree = shown?.root === root ? shown.tree : null;
        for (const session of Object.values(sessions)) {
          if (session.workspace !== root || session.hostId === null) continue;
          const moved = moves.find((move) => move.from === session.hostId);
          if (!moved) continue;
          session.hostId = moved.to;
          // A closed tab connects to the host by its new id (#233).
          const { restored } = session;
          const saved = restored && movedTab(restored.saved, moves);
          const closed = saved && closedTarget(saved, root);
          if (saved && closed) {
            const { target, name, title } = closed;
            restored.saved = saved;
            session.source = { kind: "target", target, name, title };
            session.name = name;
            session.title = title;
          }
          const host = tree ? findHost(tree, moved.to) : null;
          if (session.profileLogin && host) session.profileLogin.host = host;
        }
        // The view tabs are of the workspace shown.
        if (inventory.workspace?.root !== root) return;
        for (const item of viewTabs) {
          if (
            (item.view !== "configs" &&
              item.view !== "forwards" &&
              item.view !== "tools" &&
              item.view !== "host") ||
            item.subject === null
          )
            continue;
          const moved = moves.find((move) => move.from === item.subject);
          if (moved) {
            void edit(
              {
                kind: "retargetView",
                view: item.view,
                from: moved.from,
                to: moved.to,
              },
              undefined,
              false,
            );
          }
        }
        if (viewTabs.some((item) => item.view === "files"))
          void edit({ kind: "moveFiles", moves }, undefined, false);
      });
    }),
  );

  /** The view tabs, by tab id, as the core's layout names them. */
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

  /** Drops the sessions of tabs no longer in the layout (their terminals go),
   * and the drafts of closed job tabs. */
  function forgetClosedTabs() {
    forgetClosedDrafts(
      new Set(
        viewTabs.flatMap((item) =>
          item.view === "job" && item.subject ? [item.subject] : [],
        ),
      ),
    );
    for (const key of Object.keys(sessions)) {
      const tab = Number(key);
      if (!placement.has(tab)) {
        delete sessions[tab];
        delete states[tab];
        delete sizes[tab];
        marks.forget(tab);
      }
    }
  }

  // Terminals are placed over their pane's body rather than inside it, so
  // that moving a tab to another pane keeps its terminal (and session).
  const panesArea = new PaneRects();
  /** Where each pane's body is, relative to the panes' area. */
  const rects = $derived(panesArea.rects);

  // Panes can move without changing size (another pane closing).
  $effect(() => {
    if (layout) void tick().then(() => panesArea.measure());
  });

  /** The session's host id, if that host is in the open workspace. */
  function liveHost(session: OpenSession): string | null {
    return session.hostId !== null &&
      session.workspace === inventory.workspace?.root
      ? session.hostId
      : null;
  }

  /** Whose pins the button bar lists: the active pane's session's host (the
   * bar spans the window, above the status line, and follows the active
   * pane). Derived in two steps so that only a change of host, not of
   * `sessions`, makes the bar ask the core again. */
  const buttonHost = $derived(
    snippetTab === null ? undefined : liveHost(sessions[snippetTab]),
  );
  const buttonSource = $derived(
    buttonHost === undefined ? null : { host: buttonHost },
  );

  /** What applies to the session's pastes and colours: its host's, as the
   * workspace now sets them (live), else as they were when it opened. */
  function safetyOf(session: OpenSession): PasteSafety {
    const id = liveHost(session);
    return (id ? hostSafety(id) : null) ?? session.safety;
  }

  /** The session's host's role, likewise. */
  function roleOf(session: OpenSession): Role | null {
    const id = liveHost(session);
    return id ? hostRole(id) : session.role;
  }

  /** Whether `tab` is in the multi-send group. */
  function inGroup(tab: TabId): boolean {
    return layout?.group.includes(tab) ?? false;
  }

  /** The group, as the snippet panel and questions name it. */
  function groupName(): string {
    return `the multi-send group (${layout?.groupSize ?? 0})`;
  }

  /** Whether `tab` opened a shell on this computer. */
  function isLocalShell(tab: TabId): boolean {
    const source = sessions[tab]?.source;
    return source?.kind === "target" && source.target.kind === "local";
  }

  /** Adds `tab` to the multi-send group, or takes it out. View tabs never
   * join (the core refuses them too). */
  function toggleGroup(tab: TabId) {
    if (!sessions[tab]) return;
    // A local shell never joins (#22; the shell refuses it too).
    if (isLocalShell(tab)) return;
    if (inGroup(tab)) void edit({ kind: "leaveGroup", tab }, undefined, false);
    else
      void join([tab], (confirmed) => ({ kind: "joinGroup", tab, confirmed }));
  }

  /** Adds every tab of `pane` to the multi-send group. */
  function joinPane(pane: PaneId) {
    const joining = () =>
      (panes.find((each) => each.id === pane)?.tabs ?? []).filter(
        (tab) => sessions[tab] && !inGroup(tab) && !isLocalShell(tab),
      );
    void join(
      joining(),
      (confirmed) => ({ kind: "joinPane", pane, confirmed }),
      joining,
    );
  }

  /**
   * Makes the layout edit `edition` gives, which adds `tabs` to the
   * multi-send group, once the user agrees if the core says any of them
   * must be confirmed (production sessions): one question names them all.
   * The edit says whether that question was answered: the shell refuses a
   * production join that was not (#123), and the refusal is said. If
   * `current` (what the edit would add now) gained a tab while the user
   * was asked (one dragged into the pane), they are asked again.
   */
  async function join(
    tabs: TabId[],
    edition: (confirmed: boolean) => LayoutEdit,
    current?: () => TabId[],
  ) {
    const change = edition(false);
    let production: TabId[];
    try {
      production = await joinConfirmations(
        tabs
          .filter((tab) => sessions[tab])
          .map((tab) => ({ tab, safety: safetyOf(sessions[tab]) })),
      );
    } catch {
      return;
    }
    if (production.length > 0) {
      const agreed = await new Promise<boolean>((answer) => {
        joining = {
          pane:
            change.kind === "joinPane"
              ? change.pane
              : (placement.get(tabs[0])?.pane ?? null),
          production: production.map((tab) => sessions[tab]?.name ?? ""),
          count: tabs.length,
          answer,
        };
      });
      joining = null;
      requestKeys();
      if (!agreed) return;
      const now = current?.() ?? tabs;
      if (now.some((tab) => !tabs.includes(tab))) {
        return join(now, edition, current);
      }
    }
    let changed;
    try {
      changed = await editLayout(edition(production.length > 0));
    } catch (error) {
      inventory.editError = `Cannot add to the multi-send group: ${error}`;
      return;
    }
    adopt(changed.layout);
    forgetClosedTabs();
  }

  /**
   * Pastes into every member of the multi-send group, in any window, as
   * pasted in a member of this one (#36, #87): the core plans it once for
   * all; if any member's own rules would ask, one question over the tab
   * pasted in shows the text, the line count and the members (as for
   * production if one is). Then each member gets its lines through its
   * own terminal, with its own delay; one that ends stops, the rest go on.
   */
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
    failed: (error) => {
      inventory.editError = `Cannot paste to the multi-send group: ${error}`;
    },
    failedShown: (error) => {
      inventory.editError = `Cannot paste to the sessions shown: ${error}`;
    },
  });

  /** The command window's targets (#119): what each reaches now, or why
   * it reaches nothing. The active session is the active pane's tab. */
  const commandReach = $derived.by((): Record<CommandTarget, Reach> => {
    const tab = activePane?.active ?? null;
    const connected = (each: TabId) =>
      !!sessions[each] &&
      !sessions[each].restored &&
      states[each] === "connected";
    const shown = panes
      .map((pane) => pane.active)
      .filter((each): each is TabId => each !== null && connected(each));
    const group = layout?.groupSize ?? 0;
    return {
      session:
        tab !== null && connected(tab)
          ? { count: 1, why: null }
          : { count: 0, why: "No connected session is active." },
      group:
        tab === null || !inGroup(tab)
          ? {
              count: group,
              why: "The active session is not in the multi-send group.",
            }
          : !connected(tab)
            ? { count: group, why: "The active session is not connected." }
            : { count: group, why: null },
      shown:
        shown.length > 0
          ? { count: shown.length, why: null }
          : { count: 0, why: "No session shown in this window is connected." },
    };
  });

  /** Opens the command window, or closes it if the keys are in it. */
  function toggleCommandWindow() {
    const inside = document.activeElement?.closest("[data-command-window]");
    if (commandWindow.open && inside) {
      closeCommandWindow();
      return;
    }
    commandWindow.open = true;
    commandWindow.focusRequest += 1;
  }

  function closeCommandWindow() {
    commandWindow.open = false;
    requestKeys();
  }

  /**
   * Enter in the command window (#119): the text goes where the user chose
   * by the window's own paste paths, so the production question and the
   * line-break question apply. This session alone is a paste into it
   * (`sendText`), the group a group paste from it, the sessions shown one
   * plan for all of them (`GroupPaste.pasteShown`, planned by the core).
   */
  function sendCommand(text: string, target: CommandTarget): boolean {
    const tab = activePane?.active ?? null;
    if (target === "shown") {
      const shown: ShownSession[] = [];
      for (const pane of panes) {
        const each = pane.active;
        const session = each === null ? null : sessions[each];
        const id = each === null ? null : terminals[each]?.sessionId();
        if (each === null || !session || session.restored) continue;
        if (states[each] !== "connected" || id == null) continue;
        shown.push({
          tab: each,
          session: id,
          name: session.name,
          safety: safetyOf(session),
        });
      }
      if (shown.length === 0 || tab === null) return false;
      // The question is shown over the active session, or the first.
      const over = shown.some((each) => each.tab === tab) ? tab : shown[0].tab;
      groupPaste.pasteShown(over, shown, text);
    } else if (tab === null) {
      return false;
    } else if (target === "group") {
      if (!inGroup(tab)) return false;
      groupPaste.paste(tab, text);
    } else if (!terminals[tab]?.sendText(text)) {
      inventory.editError = "Cannot send: the session is no longer connected.";
      return false;
    }
    return true;
  }

  // The group changed in another window: its markers and size here too.
  void onLayoutChanged((next) => adopt(next));
  // A group paste's question open since before the change closes (#123).
  $effect(() => {
    const revision = layout?.groupRevision;
    if (revision !== undefined)
      untrack(() => groupPaste.groupChanged(revision));
  });

  function tabState(tab: TabId): TabInfo["state"] {
    if (sessions[tab]?.restored) return "disconnected";
    const state = states[tab] ?? "connecting";
    return state === "closed" ? "disconnected" : state;
  }

  // Kept layouts (#104): the last run's, offered at a start, and the ones
  // saved by name. Restoring never connects: each tab comes back closed.

  /** The layout the last run left, on offer; null: none or answered. */
  let layoutOffered = $state<OfferedLayout | null>(null);
  /** The names of the layouts saved for the open workspace. */
  let savedLayouts = $state<string[]>([]);
  /** The workspace the layout being named is saved for, by its root; null:
   * none is. */
  let savingLayout = $state<WorkspaceRoot | null>(null);
  let saveLayoutError = $state<string | null>(null);

  // The offer is the open workspace's: asked again when it changes.
  $effect(() => {
    const root = inventory.workspace?.root;
    layoutOffered = null;
    savedLayouts = [];
    if (!root) return;
    let last = true;
    void layoutOffer().then(
      (offer) => {
        if (last) layoutOffered = offer;
      },
      () => {},
    );
    void readSavedLayouts();
    return () => (last = false);
  });

  /** Counts the readings of `savedLayouts`: an earlier one can answer after
   * a later one (#494). */
  let namesRead = 0;
  async function readSavedLayouts() {
    const mine = ++namesRead;
    const root = inventory.workspace?.root;
    const names = await layoutNames().catch(() => null);
    if (names && mine === namesRead && inventory.workspace?.root === root)
      savedLayouts = names;
  }

  /** The offer is for a window with nothing in it: a start, not a run
   * that has tabs to lose track of. */
  const noTabsOpen = $derived(panes.every((pane) => pane.tabs.length === 0));

  /** Restored tabs still closed. */
  const closedTabs = $derived(
    Object.entries(sessions)
      .filter(([, session]) => session.restored)
      .map(([key]) => Number(key)),
  );
  /** The closed tabs whose host is not production, as far as the page
   * knows: what the button says. The core decides when they connect. */
  const reconnectableTabs = $derived(
    closedTabs.filter((tab) => !sessions[tab]?.restored?.production),
  );

  /**
   * Asks the core to connect the closed tabs `tabs` (#104): `named` is the
   * one whose own button was pressed. The core decides from the workspace as
   * it is now and refuses a production host unless it is named alone, by a
   * button that said it is one; a tab it left closed shows as production
   * from then on.
   */
  async function connectClosed(tabs: TabId[], named: OwnButton | null) {
    const mark = keyMark();
    // The core releases none whose workspace is not open any more (#518).
    const workspace = sessions[tabs[0]]?.restored?.workspace ?? NO_WORKSPACE;
    let result;
    try {
      result = await connectRestored(workspace, tabs, named);
    } catch (error) {
      inventory.editError = `The tabs could not be connected: ${error}`;
      return;
    }
    openAllRestored(result.released, named === null ? Date.now() : null, mark);
    for (const tab of tabs) {
      const session = sessions[tab];
      if (session?.restored && !result.released.includes(tab)) {
        session.restored.production = true;
      }
    }
  }

  /** Opens the closed tabs `tabs`, which the core released. `together`:
   * when they were asked for, if no one of them was, so that one finds out
   * whether a stored password is right before the others send it (#488).
   * `mark`: the `keyMark()` as they were asked for. */
  function openAllRestored(
    tabs: TabId[],
    together: number | null,
    mark?: number,
  ) {
    for (const tab of tabs) openRestored(tab, together ?? undefined, mark);
  }

  /** Opens the session of the closed tab `tab`, which the core released:
   * it connects as its target says. */
  function openRestored(
    tab: TabId,
    together: number | undefined,
    mark?: number,
  ) {
    const session = sessions[tab];
    if (!session?.restored) return;
    session.restored = undefined;
    if (session.source.kind === "target")
      session.source = { ...session.source, restored: true, together };
    if (session.hostId && session.source.kind === "target") {
      const { target } = session.source;
      if (throughJumpHost(target)) {
        const hostId = session.hostId;
        resolveSettings(session.workspace ?? NO_WORKSPACE, {
          kind: "host",
          id: hostId,
        }).then(
          (settings) => {
            const jump = jumpHostOf(hostId, settings);
            if (sessions[tab]) sessions[tab].jumpHost = jump;
          },
          () => {},
        );
      }
    }
    requestKeys(mark);
  }

  /** The tab as a session of this page, closed; `workspace`: the one whose
   * layout it is of, by its root. */
  function closedSession(
    restored: RestoredTab,
    workspace: WorkspaceRoot,
  ): OpenSession | null {
    const closed = closedTarget(restored.saved, workspace);
    if (!closed) return null;
    const { target, name, title, address, safety, role } = closed;
    return {
      source: { kind: "target", target, name, title },
      name,
      title,
      address,
      jumpHost: null,
      hostId: closed.host,
      workspace: closed.workspace,
      safety,
      role,
      restored: {
        production: restored.production,
        workspace,
        saved: restored.saved,
      },
    };
  }

  /** Whether any tab has a session running: opening a layout would end it. */
  function sessionsRunning(): boolean {
    return Object.keys(sessions).some((key) => {
      const tab = Number(key);
      return !sessions[tab].restored && tabState(tab) !== "disconnected";
    });
  }

  /** Says that a layout does not open while sessions run; whether they do. */
  function refusedBySessions(): boolean {
    if (!sessionsRunning()) return false;
    inventory.editError =
      "Close the open sessions first: opening a layout replaces the tabs.";
    return true;
  }

  /** A layout about to replace Files tabs with transfers or unsaved text
   * (#538), or a tab with a form not saved, waiting for the user's answer. */
  let replacing = $state<{
    /** The layout's name; null: the one of the last run. */
    layout: string | null;
    transfers: number;
    edits: number;
    forms: string[];
    decide: (open: boolean) => void;
  } | null>(null);

  /** Counts the layouts asked for: on a slow disk the user may pick another
   * one, or the same again, while the first is read (#494). */
  let layoutsAsked = 0;

  /** A layout waits for an import, or another change of the workspace, that
   * takes long: said meanwhile. */
  let layoutWaits = $state(false);
  const LAYOUT_WAIT_SAID_MS = 700;

  /** Brings a kept layout back, its tabs closed. What the tabs it replaces
   * would lose is asked about first, as on a switch of workspace (#538). */
  async function restoreKept(source: LayoutSource) {
    if (refusedBySessions()) return;
    const workspace = workspaceHere();
    // Ahead of the questions: the layout then replaces the tabs without
    // waiting for the disk it is kept on (#494).
    const mine = ++layoutsAsked;
    const long = setTimeout(() => {
      if (mine === layoutsAsked) layoutWaits = true;
    }, LAYOUT_WAIT_SAID_MS);
    try {
      await readLayout(workspace, source);
    } catch (error) {
      if (mine !== layoutsAsked) return;
      inventory.editError = `The layout could not be opened: ${error}`;
      return requestKeys();
    } finally {
      clearTimeout(long);
      if (mine === layoutsAsked) layoutWaits = false;
    }
    if (mine !== layoutsAsked) return;
    // Session windows keep what they have open: only this window's tabs are
    // replaced, and windows of nothing but closed tabs.
    const losing = await beforeTabsClose("opening the layout", false);
    if (!losing) return requestKeys();
    const { transfers, edits } = losing;
    const forms = unsavedFormsInTabs();
    if (transfers + edits + forms.length > 0) {
      const go = await new Promise<boolean>((decide) => {
        replacing = {
          layout: source.kind === "named" ? source.name : null,
          transfers,
          edits,
          forms,
          decide,
        };
      });
      replacing = null;
      if (!go) return requestKeys();
    }
    // Whether its tabs connect at once, and which of them are production.
    await Promise.all([preferencesSaved(), hostSavesDone()]);
    // One may have started while the questions waited.
    if (refusedBySessions()) return requestKeys();
    let restored;
    try {
      restored = await restoreLayout(workspace, source);
    } catch (error) {
      inventory.editError = `The layout could not be opened: ${error}`;
      return requestKeys();
    }
    losing.settled();
    layoutOffered = null;
    // A newer layout is shown already if closed tabs arrived meanwhile
    // (`onClosedArrived`): what it has stays.
    const newer = layout !== null && layout.revision > restored.layout.revision;
    for (const key of Object.keys(sessions)) {
      const tab = Number(key);
      if (newer && placement.has(tab)) continue;
      delete sessions[tab];
      delete states[tab];
      delete sizes[tab];
    }
    for (const tab of restored.tabs) {
      const session = closedSession(tab, workspace);
      if (session) sessions[tab.tab] = session;
    }
    adopt(restored.layout);
    forgetClosedTabs();
    if (restored.dropped > 0) {
      inventory.editError = `${restored.dropped} ${restored.dropped === 1 ? "tab was" : "tabs were"} left out: ${restored.dropped === 1 ? "its host is" : "their hosts are"} no longer in the workspace.`;
    }
    // Only what the user chose connects by itself, and never a production
    // host (the core leaves those out of `released`).
    openAllRestored(restored.released, restored.together);
    // Its session windows open beside this one, their tabs closed (#233).
    if (restored.windows.length > 0) {
      try {
        await openLayoutWindows(restored.windows);
      } catch (error) {
        inventory.editError = `A session window of the layout could not be opened: ${error}`;
      }
    }
  }

  function dismissOffer() {
    layoutOffered = null;
    void dismissLayoutOffer().catch(() => {});
  }

  async function saveLayoutAs(workspace: WorkspaceRoot, name: string) {
    try {
      await saveLayoutNamed(workspace, name);
    } catch (error) {
      saveLayoutError = String(error);
      return;
    }
    savingLayout = null;
    saveLayoutError = null;
    await readSavedLayouts();
    requestKeys();
  }

  async function forgetLayout(name: string) {
    try {
      await deleteLayoutNamed(workspaceHere(), name);
    } catch (error) {
      inventory.editError = `The layout could not be deleted: ${error}`;
    }
    await readSavedLayouts();
  }

  /** The vault's master password asked over the window: the status
   * line's or the palette's Unlock (#96). */
  let vaultAsked = $state(false);
  /** Why the vault could not be locked, shown in a notice. */
  let lockFailure = $state<string | null>(null);

  /** Asks whether to close the shared connections to jump hosts (#125). */
  function askAboutJumps() {
    askToCloseJumps().catch(
      (error) =>
        (inventory.editError = `The shared connections could not be read: ${error}`),
    );
  }

  /** Locks the vault now (#96): open sessions stay connected. */
  function lockTheVault() {
    lockFailure = null;
    lockVault().then(
      () => void refreshProfiles(),
      (error) =>
        (lockFailure = `The vault could not be locked: ${error?.message ?? error}`),
    );
  }

  /** The palette's Lock or Unlock, as the vault is now (#96). */
  const vaultActions = $derived<PaletteAction[]>(
    profiles.vault === "unlocked"
      ? [
          {
            id: "vault-lock",
            label: "Lock the vault",
            words: "lock vault master password credentials away secure",
            detail: "Open sessions stay connected",
            icon: Lock,
            run: lockTheVault,
          },
        ]
      : profiles.vault === "locked"
        ? [
            {
              id: "vault-unlock",
              label: "Unlock the vault",
              words: "unlock vault master password credentials",
              detail: "Type the master password",
              icon: LockOpen,
              run: () => (vaultAsked = true),
            },
          ]
        : [],
  );

  /** The settings of the host selected as the palette opened, once the core
   * gave them: its ways in, and whether it has files. */
  let paletteHost = $state<{ id: string; settings: EffectiveSettings } | null>(
    null,
  );
  $effect(() => {
    const id =
      inventory.palette && inventory.selected?.kind === "host"
        ? inventory.selected.id
        : null;
    paletteHost = null;
    if (id === null) return;
    let stale = false;
    resolveSettings(workspaceHere(), { kind: "host", id }).then(
      (settings) => {
        if (!stale) paletteHost = { id, settings };
      },
      // Without them it lists what every host has.
      () => {},
    );
    return () => {
      stale = true;
    };
  });

  /** What the palette does with what is selected in the host list: all its
   * menu has, by name. */
  const itemActions = $derived.by<PaletteAction[]>(() => {
    if (!inventory.palette) return [];
    const { several } = inventory;
    if (several.length > 0)
      return itemPaletteActions(
        severalEntries(
          several,
          () => void connectEach({ kind: "hosts", ids: several }, prompt),
        ),
        jobTargetLabel({ kind: "hosts", ids: several }),
      );
    const host = selectedHost();
    if (host) {
      const settings =
        paletteHost?.id === host.id ? paletteHost.settings : null;
      return itemPaletteActions(
        hostEntries(host, settings, {
          connect: settings
            ? (protocol) => void prompt(host, protocol ?? null)
            : undefined,
          logs: true,
        }),
        host.name,
      );
    }
    const folder = selectedFolder();
    if (!folder) return [];
    const { path } = folder;
    const name = jobTargetLabel({ kind: "folder", path });
    return itemPaletteActions(
      folderEntries(
        { path, name },
        {
          connect: () => void connectEach({ kind: "folder", path }, prompt),
          details: () => showDetails({ kind: "folder", path }),
        },
      ),
      name,
    );
  });

  /** The session in front, for the palette: all its menu has. */
  const frontActions = $derived.by<PaletteAction[]>(() => {
    const tab = activePane?.active ?? null;
    const session = tab === null ? undefined : sessions[tab];
    if (!inventory.palette || tab === null || !session) return [];
    return sessionPaletteActions(
      terminals[tab]?.actions(true) ?? [],
      session.name,
    );
  });

  /** The palette's entries for kept layouts. */
  const layoutActions = $derived<PaletteAction[]>(
    inventory.workspace
      ? [
          {
            id: "layout-save",
            label: "Save layout as…",
            words: "layout tabs panes save name remember",
            detail: "Keeps the tabs and panes",
            icon: Save,
            run: () => {
              saveLayoutError = null;
              savingLayout = workspaceHere();
            },
          },
          ...savedLayouts.flatMap((name) => [
            {
              id: `layout-open-${name}`,
              label: `Open layout: ${name}`,
              words: "layout tabs panes restore open",
              detail: "Tabs come back closed",
              icon: LayoutPanelTop,
              run: () => void restoreKept({ kind: "named", name }),
            },
            {
              id: `layout-delete-${name}`,
              label: `Delete layout: ${name}`,
              words: "layout forget remove delete",
              detail: "",
              icon: Trash2,
              run: () => void forgetLayout(name),
            },
          ]),
        ]
      : [],
  );

  // A tab's own name and what it did while it was not shown (#106).

  /** The tab being renamed in its bar. */
  let renamingTab = $state<TabId | null>(null);
  /** What each tab not shown did since it was last shown. */
  const marks = new TabMarks();

  /** Ends a rename of `tab`: `name` is the new one, "" the default again,
   * null leaves it. The name is kept for this session (and in a layout kept
   * for later, for a host's tab). */
  function finishRename(tab: TabId, name: string | null) {
    if (renamingTab === tab) renamingTab = null;
    const session = sessions[tab];
    if (!session || name === null) {
      requestKeys();
      return;
    }
    // The core keeps the name, so that it goes with the session into a
    // window and back, and into a layout kept for later.
    const label = name.trim();
    void edit(
      {
        kind: "renameTab",
        tab,
        label: label === session.name ? null : label,
      },
      undefined,
      false,
    );
    requestKeys();
  }

  /** The tab printed something: marked if it is not shown. A bell counts
   * for more and is not taken back by output after it. */
  function noteActivity(tab: TabId, kind: "output" | "bell") {
    marks.note(tab, kind, !!placement.get(tab)?.shown);
  }

  let ringer: AudioContext | undefined;
  /** A short beep, with no file: the preference's sound. */
  function beep() {
    try {
      ringer ??= new AudioContext();
      const tone = ringer.createOscillator();
      const gain = ringer.createGain();
      tone.frequency.value = 880;
      gain.gain.value = 0.05;
      tone.connect(gain).connect(ringer.destination);
      tone.start();
      tone.stop(ringer.currentTime + 0.12);
    } catch {
      // No sound device: the mark still shows.
    }
  }

  function ring(tab: TabId) {
    marks.ring(
      tab,
      preferences.current.bell,
      !!placement.get(tab)?.shown,
      beep,
    );
  }

  // A tab that is shown has been seen.
  $effect(() => {
    marks.seen((tab) => !!placement.get(tab)?.shown);
  });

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
          // A host's Files, Port forwards and Network tools tabs are coloured as its
          // sessions are (#103, #126).
          environment:
            (shows.view === "files" ||
              shows.view === "forwards" ||
              shows.view === "tools") &&
            shows.subject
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
        name: layout?.labels?.[tab] ?? session.name,
        title: session.title,
        role: roleOf(session),
        environment: safetyOf(session).environment,
        state: tabState(tab),
        member: inGroup(tab),
        unseen: marks.of(tab),
        renamed: !!layout?.labels?.[tab],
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
    newTab: (pane) => {
      view = { kind: "quick" };
      void edit({ kind: "showConnectView", pane });
    },
    refocus: () => requestKeys(),
    split: (pane, direction) => void edit({ kind: "split", pane, direction }),
    closePane: (pane) => void edit({ kind: "closePane", pane }),
    renaming: () => renamingTab,
    startRename: (tab) => {
      if (sessions[tab]) renamingTab = tab;
    },
    rename: (tab, name) => finishRename(tab, name),
    tabList: (pane, x, y) => {
      const tabs = panes.find((each) => each.id === pane)?.tabs ?? [];
      tabMenu = {
        x,
        y,
        entries: tabs.flatMap((each) => {
          const info = handlers.tab(each);
          if (!info) return [];
          const mark =
            info.unseen === "bell"
              ? " (rang the bell)"
              : info.unseen === "output"
                ? " (new output)"
                : "";
          return [
            {
              id: `tab-${each}`,
              label: `${info.name}${info.name === info.title ? "" : ` — ${info.title}`}${mark}`,
              run: () => {
                requestKeys();
                void edit({ kind: "activate", tab: each });
              },
            },
          ];
        }),
      };
    },
    divider: (pane, direction, ratio) =>
      void edit(
        { kind: "setDivider", pane, direction, ratio },
        undefined,
        false,
      ),
    joinPane,
    menu: (tab, x, y) => {
      const actions = sessions[tab] ? (terminals[tab]?.actions() ?? []) : [];
      tabMenu = {
        x,
        y,
        entries: [
          ...actions,
          ...(sessions[tab]
            ? [
                {
                  id: "rename-tab",
                  label: "Rename tab",
                  run: () => (renamingTab = tab),
                },
              ]
            : []),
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

  /** Closes `tab`, first asking if its session is still live, or if it
   * is a Files tab with transfers running or waiting. */
  function closeTab(tab: TabId) {
    const shows = layout ? viewOf(layout, tab) : null;
    if (shows) {
      // The host editor's unsaved edits are asked about first (#10).
      if (shows.view === "host") {
        const host = shows.subject ?? following.host;
        void settleUnsaved(host ? [host] : [], "closing the tab").then((go) => {
          if (!go) return requestKeys();
          go();
          closeViewTab(tab, true);
        });
        return;
      }
      // So are a snippet editor's (#10).
      if (shows.view === "snippet") {
        void settleUnsavedSnippets([tab], "closing the tab").then((go) => {
          if (!go) return requestKeys();
          closeViewTab(tab, true);
        });
        return;
      }
      if (
        shows.view === "files" &&
        shows.subject &&
        (activeTransfers(shows.subject) > 0 || unsavedEdit(shows.subject))
      )
        closingFiles = { tab };
      else {
        const form = unsavedFormIn(shows.view);
        if (form === null) closeViewTab(tab);
        else if (closingForm?.tab !== tab)
          closingForm = {
            tab,
            view: shows.view,
            form,
            root: inventory.workspace?.root ?? null,
          };
      }
      return;
    }
    if (!sessions[tab]) return;
    if (tabState(tab) !== "disconnected") {
      closing = tab;
      return;
    }
    void edit({ kind: "closeTab", tab });
  }

  // The Files tab's question goes with the tab, which a rename can close
  // (#463).
  $effect(() => {
    if (closingFiles && !placement.has(closingFiles.tab)) closingFiles = null;
  });

  // So does that about a form, which goes with its workspace too, and once a
  // save that was under way has ended.
  $effect(() => {
    const root = inventory.workspace?.root ?? null;
    if (
      closingForm &&
      (closingForm.root !== root ||
        !placement.has(closingForm.tab) ||
        unsavedFormIn(closingForm.view) === null)
    )
      closingForm = null;
  });

  // A session that ends while its closing waits needs no confirmation.
  $effect(() => {
    if (closing !== null && tabState(closing) === "disconnected")
      confirmClose();
  });

  /** The job still running that the view tab `tab` shows (a job tab once
   * started, or a run's tab), if any. */
  function runningJobOf(tab: TabId): LiveJob | undefined {
    const shows = layout ? viewOf(layout, tab) : null;
    if (!shows?.subject) return undefined;
    const run =
      shows.view === "job"
        ? jobDrafts[shows.subject]?.run
        : shows.view === "run"
          ? shows.subject
          : null;
    const job = run ? liveJob(run) : undefined;
    return job && !job.finished ? job : undefined;
  }

  /** What closing a running job's tab says: the job goes on. */
  let jobNotice = $state<{ run: string; text: string } | null>(null);
  let jobNoticeTimer: ReturnType<typeof setTimeout> | undefined;

  /** Closes the view tab `tab`, never asking. A job it shows goes on
   * running, and (unless `quiet`) a notice says so. */
  function closeViewTab(tab: TabId, quiet = false) {
    const job = quiet ? undefined : runningJobOf(tab);
    if (job) {
      jobNotice = {
        run: job.run,
        text: `${stepTitle(job.plan.step)} on ${job.label} goes on running.`,
      };
      clearTimeout(jobNoticeTimer);
      jobNoticeTimer = setTimeout(() => (jobNotice = null), 10000);
    }
    void edit({ kind: "closeTab", tab });
  }

  // Job, run, config history, Files, Port forwards, host editor, import, fill-in
  // review and neighbour tabs belong to the workspace they were opened in (host ids, run
  // ids and folders mean nothing elsewhere): switching closes them. Their
  // jobs go on running.
  let shownRoot: string | null | undefined = undefined;
  $effect(() => {
    const root = inventory.workspace?.root ?? null;
    untrack(() => {
      if (shownRoot !== undefined && root !== shownRoot) {
        for (const item of viewTabs) {
          if (
            item.view === "job" ||
            item.view === "run" ||
            item.view === "configs" ||
            item.view === "files" ||
            item.view === "forwards" ||
            // Those of no host go on: they are about no workspace.
            (item.view === "tools" && item.subject !== null) ||
            item.view === "host" ||
            item.view === "snippet" ||
            item.view === "csv-import" ||
            item.view === "nornir-import" ||
            item.view === "ssh-config-import" ||
            item.view === "securecrt-import" ||
            item.view === "mobaxterm-import" ||
            item.view === "putty-import" ||
            item.view === "enrich" ||
            item.view === "neighbours" ||
            item.view === "checks"
          )
            void edit({ kind: "closeTab", tab: item.tab }, undefined, false);
        }
        // Runs in windows of their own too (#77).
        void closeDetachedWindows().catch(() => {});
      }
      shownRoot = root;
    });
  });

  function confirmClose() {
    const tab = closing;
    closing = null;
    if (tab !== null) void edit({ kind: "closeTab", tab });
  }

  const host = $derived(selectedHost());
  const folder = $derived(selectedFolder());

  // The rail and the side view it selects (its width and whether it is
  // folded are the left panel's preferences): the width from the
  // preferences, or the one being dragged. There is no right column: host
  // and folder details are a sheet over the Hosts view (#64).
  let liveLeft = $state<number | null>(null);
  let windowWidth = $state(window.innerWidth);
  /** Whether two panes stand side by side in `node`. */
  const sideBySide = (node: LayoutNode): boolean =>
    node.kind === "split" &&
    (node.direction === "right" || node.children.some(sideBySide));
  /** The terminal area keeps at least this much when the side view widens:
   * more with panes side by side, where the top-right one takes what the
   * window's buttons need and would leave the other a dozen columns. */
  const minCentre = $derived(layout && sideBySide(layout.root) ? 520 : 320);
  /** The activity rail's width: with names under its icons, or without. */
  const rail = $derived(preferences.current.railNames ? 64 : 48);
  const sideView = $derived(preferences.current.sideView);
  const leftShown = $derived(!preferences.current.leftPanelHidden);
  const leftWidth = $derived(liveLeft ?? preferences.current.leftPanelWidth);
  /** How wide the side view may get without squeezing the terminal. */
  const widest = $derived(
    Math.min(PANEL_WIDTHS.max, windowWidth - rail - minCentre),
  );
  // In a narrow window the side view gives way, not the terminals' area:
  // that keeps what its top-right pane needs for the window's buttons
  // (#120: they left the window) and a terminal worth reading, so the side
  // view may be narrower than its width.
  const MIN_SIDE = 200;
  const fittingLeft = $derived(Math.min(leftWidth, Math.max(MIN_SIDE, widest)));
  const columns = $derived(
    [
      `${rail}px`,
      leftShown ? `minmax(0, ${fittingLeft}px)` : null,
      "minmax(min-content, 1fr)",
    ]
      .filter(Boolean)
      .join(" "),
  );
  /** The side view's width as shown, which a narrow window may cut. */
  let shownLeft = $state<number | null>(null);

  /** The Snippets view, with the session of `tab` as the one they go to. */
  async function showSnippetsFor(tab: TabId) {
    // The terminal used last may be another window's (#86).
    await terminalUsed(tab);
    void edit({ kind: "activate", tab }, undefined, false);
    void changePreferences({ sideView: "snippets", leftPanelHidden: false });
  }

  function toggleSideView() {
    void changePreferences({
      leftPanelHidden: !preferences.current.leftPanelHidden,
    });
  }

  /** The details sheet is shown: open, with something selected to show,
   * over the Hosts view. */
  const detailsShown = $derived(
    inventory.details &&
      Boolean(host || folder) &&
      sideView === "hosts" &&
      leftShown,
  );

  // The sheet closes with what it showed (deleted, say) and with the Hosts
  // view (another view chosen, or the side view folded).
  $effect(() => {
    if (inventory.details && !detailsShown) inventory.details = false;
  });

  /** Opens the details sheet on `item` (the selection if none), bringing
   * back the Hosts view it lies over. */
  function showDetails(item: Item | null = inventory.selected) {
    if (!item) return;
    if (sideView !== "hosts" || !leftShown) {
      void changePreferences({ sideView: "hosts", leftPanelHidden: false });
    }
    openDetails(item);
  }

  function closeDetails() {
    inventory.details = false;
    requestKeys();
  }

  /** What a rail icon (or its shortcut) does: shows `view`, or folds the
   * side view if it already shows it. */
  function selectView(view: SideView) {
    if (view === sideView && leftShown) {
      void changePreferences({ leftPanelHidden: true });
    } else {
      void changePreferences({ sideView: view, leftPanelHidden: false });
    }
  }

  /** A palette entry for each local shell (#210), so that one other than
   * the default is a few keys away too. */
  const shellActions = $derived<PaletteAction[]>(
    (shellList.shells ?? []).map((shell) => ({
      id: `local-shell:${shell.id}`,
      label: `New local shell: ${shell.name}`,
      words: "terminal command line",
      detail: shell.own
        ? "Your own shell, in a new tab"
        : "A shell on this computer, in a new tab",
      icon: SquareTerminal,
      run: () => localShell(shell.id),
    })),
  );
  // Listed when the palette first opens, if nothing has yet.
  $effect(() => {
    if (inventory.palette && untrack(() => shellList.shells) === null)
      void refreshShells();
  });

  /** What the palette reaches besides hosts and snippets (#76): every
   * side view, the view tabs that need no subject, creating, importing and
   * switching the workspace. New hosts, folders and imports go to the
   * selected folder (or the selected host's), as the add control's. */
  const paletteActions: PaletteAction[] = [
    ...SIDE_VIEWS.map((each) => ({
      id: `side-${each.view}`,
      label: each.name,
      words: `side view show ${each.view} ${each.view === "backups" ? "config configuration" : ""}`,
      detail: `Side view · Ctrl+Shift+${each.key}`,
      icon: SIDE_VIEW_ICONS[each.view],
      run: () =>
        void changePreferences({ sideView: each.view, leftPanelHidden: false }),
    })),
    {
      id: "fold-side-view",
      label: "Fold or unfold the side view",
      words: "hide show toggle panel",
      detail: "Ctrl+Shift+B",
      icon: PanelLeft,
      run: toggleSideView,
    },
    {
      id: "command-window",
      label: "Command window",
      words: "send line type write multi-send broadcast all sessions shown",
      detail: "Write a line, then send it · Ctrl+Shift+Y",
      icon: SquareTerminal,
      run: () => {
        commandWindow.open = true;
        // After the palette has closed and handed its focus back.
        setTimeout(() => (commandWindow.focusRequest += 1), 0);
      },
    },
    {
      id: "local-shell",
      label: "New local shell",
      words: "terminal powershell cmd wsl bash zsh command line",
      detail: "A shell on this computer, in a new tab",
      icon: SquareTerminal,
      run: () => localShell(),
    },
    {
      id: "ping",
      label: "Ping an address",
      words: "network tools icmp reachable",
      detail: "From this computer",
      icon: Radar,
      run: () => openTool("ping"),
    },
    {
      id: "trace",
      label: "Traceroute to an address",
      words: "network tools tracert hops path",
      detail: "From this computer",
      icon: Route,
      run: () => openTool("trace"),
    },
    {
      id: "subnet",
      label: "Subnet calculator",
      words: "network tools cidr mask wildcard prefix ip split",
      detail: "Open in a tab",
      icon: Calculator,
      run: () => openTool("subnet"),
    },
    {
      id: "mac",
      label: "MAC vendor lookup",
      words: "network tools oui maker address manufacturer",
      detail: "Open in a tab",
      icon: EthernetPort,
      run: () => openTool("mac"),
    },
    {
      id: "new-host",
      label: "New host",
      words: "add create device",
      detail: "In the selected folder",
      icon: ServerPlus,
      run: () => newHost(targetFolder()),
    },
    {
      id: "new-folder",
      label: "New folder",
      words: "add create",
      detail: "In the selected folder",
      icon: FolderPlus,
      run: () => newFolder(targetFolder()),
    },
    {
      id: "csv-import",
      label: "Import from CSV",
      words: "hosts spreadsheet add",
      detail: "Open in a tab",
      icon: VIEWS["csv-import"].icon,
      run: () => openCsvImport(targetFolder()),
    },
    {
      id: "nornir-import",
      label: "Import from Nornir",
      words: "hosts inventory yaml add",
      detail: "Open in a tab",
      icon: VIEWS["nornir-import"].icon,
      run: () => openNornirImport(targetFolder()),
    },
    {
      id: "ssh-config-import",
      label: "Import from SSH config",
      words: "hosts openssh ssh_config proxyjump add",
      detail: "Open in a tab",
      icon: VIEWS["ssh-config-import"].icon,
      run: () => openSshConfigImport(targetFolder()),
    },
    {
      id: "securecrt-import",
      label: "Import from SecureCRT",
      words: "hosts sessions export ini add",
      detail: "Open in a tab",
      icon: VIEWS["securecrt-import"].icon,
      run: () => openSessionImport("securecrt", targetFolder()),
    },
    {
      id: "mobaxterm-import",
      label: "Import from MobaXterm",
      words: "hosts sessions mxtsessions bookmarks add",
      detail: "Open in a tab",
      icon: VIEWS["mobaxterm-import"].icon,
      run: () => openSessionImport("mobaxterm", targetFolder()),
    },
    {
      id: "putty-import",
      label: "Import from PuTTY or KiTTY",
      words: "hosts sessions putty kitty registry reg add",
      detail: "Open in a tab",
      icon: VIEWS["putty-import"].icon,
      run: () => openSessionImport("putty", targetFolder()),
    },
    {
      id: "export-hosts",
      label: "Export hosts",
      words: "save csv json list inventory",
      detail: "Those the list shows",
      icon: FileText,
      run: () => void exportHosts(),
    },
    {
      id: "new-filter",
      label: "Save a filter",
      words: "new saved filter condition hosts",
      detail: "Hosts that meet a condition, as a button in the Hosts view",
      icon: ListFilter,
      run: () => newFilter(),
    },
    {
      id: "edit-host",
      label: "Edit host",
      words: "host details settings change edit form",
      detail: EDIT_HOST_SHORTCUT,
      icon: VIEWS.host.icon,
      run: () => openViewTab(HOST_EDITOR),
    },
    {
      id: "new-snippet",
      label: "New snippet",
      words: "snippets commands variables editor add create",
      detail: "Open in a tab",
      icon: VIEWS.snippet.icon,
      run: () => openViewTab({ view: "snippet", subject: null }),
    },
    {
      id: "tftp-server",
      label: "TFTP server",
      words: "tftp serve files folder image firmware config upload copy device",
      detail: "Serve a folder to devices for a while",
      icon: Server,
      run: () => (tftpPanel = true),
    },
    {
      id: "sftp-server",
      label: "SFTP server",
      words:
        "sftp ssh serve files folder image firmware config upload copy device",
      detail: "Serve a folder to devices for a while, with a one-time login",
      icon: Server,
      run: () => (sftpPanel = true),
    },
    {
      id: "ftp-server",
      label: "FTP server",
      words: "ftp serve files folder image firmware config upload copy device",
      detail: "Serve a folder to old devices for a while, not encrypted",
      icon: Server,
      run: () => (ftpPanel = true),
    },
    {
      id: "close-shared-jumps",
      label: "Close shared connections",
      words:
        "close shared connections jump host bastion log out logout disconnect",
      detail: "Asks first, saying what goes over them",
      icon: Unlink,
      run: askAboutJumps,
    },
    {
      id: "switch-workspace",
      label: "Switch workspace",
      words: "open create add workspaces folder",
      detail: "Ctrl+Shift+O",
      icon: FolderOpen,
      run: () => (switcher = true),
    },
    ...(
      [
        [
          "preferences",
          "Settings",
          "settings preferences options theme font scrollback python updates",
          "Ctrl+,",
        ],
        [
          "platforms",
          "Platform definitions",
          "platforms prompts paging privilege show config devices jobs",
          "Open in a tab",
        ],
        [
          "highlights",
          "Highlight rules",
          "highlighting keywords patterns colours colors",
          "Open in a tab",
        ],
        [
          "neighbours",
          "Neighbours",
          "lldp cdp neighbors discovery topology ports cables connected",
          "What is connected to which port",
        ],
        [
          "checks",
          "Configuration checks",
          "compliance audit rules standards backups configs",
          "What the backups have and lack, by your rules",
        ],
        [
          "python-setup",
          "Python setup",
          "environment interpreter scripts nornir netmiko napalm",
          "Open in a tab",
        ],
      ] as const
    ).map(([view, label, words, detail]) => ({
      id: view,
      label,
      words,
      detail,
      icon: VIEWS[view].icon,
      run: () => openViewTab({ view, subject: null }),
    })),
    ...SETTINGS_SECTIONS.filter(([id]) => id !== "organisation").map(
      ([id, name]) => ({
        id: `settings-${id}`,
        label: `Settings: ${name}`,
        words: "preferences options",
        detail: "Open at this section",
        icon: VIEWS.preferences.icon,
        run: () => openSettings(id),
      }),
    ),
  ];

  // The tree's filters apply whichever side view is shown.
  trackFilterView();

  void loadPreferences();
  void loadReservedKeys();
  // Jobs are the shell's (#77): what already ran shows after a reload.
  void startLiveJobs();
  // A run docked back from its own window opens as a tab here.
  void onDockRun((run) => {
    requestKeys();
    openRunTab(run);
  });
  // A config history docked back likewise (#78), and its Back up now
  // opens the backup's tab here.
  void onDockConfigs((host) => {
    requestKeys();
    openConfigHistory(host);
  });
  void onBackUpHost((host) => {
    const tree = inventory.workspace?.tree;
    openBackup(
      { kind: "hosts", ids: [host] },
      (tree && findHost(tree, host)?.name) ?? host,
    );
  });
  trackHighlightRules();
  // Where a session can move: Open in window offers each session window.
  trackSessionWindows();
  void startUpdates();
  // The organisation's policy (#176): what it locks and what is wrong with
  // it shows here within a minute; the update check follows it at once.
  void followPolicy();
  $effect(() => {
    if (policy.view) updateRuleIs(policyRule("update_check"));
  });
  // Python features stay off until an interpreter is chosen and works.
  void refreshPython();

  /** Sessions that installing an update would end. */
  const liveSessions = $derived(
    Object.values(states).filter(
      (state) => state === "connecting" || state === "connected",
    ).length,
  );

  // Ctrl+scroll sizes the terminal font (TerminalSession), never the page.
  // (Svelte's own wheel listeners are passive, so this one is added here.)
  window.addEventListener(
    "wheel",
    (event) => {
      if (event.ctrlKey) event.preventDefault();
    },
    { passive: false },
  );

  // The whole app follows the theme (themes.css), the system's by default.
  $effect(() => {
    showTheme();
    // Text shown in monospace (outputs, configs) in the terminal font,
    // here and in detached windows.
    document.documentElement.style.setProperty(
      "--font-mono",
      fontStack(preferences.current.fontFamily),
    );
  });

  appName().then((value) => {
    name = value;
    document.title = value;
  });

  /**
   * Before every tab of this window closes (quitting, another workspace, a
   * kept layout opened): asks about the unsaved edits of the host editors
   * (#10), then of the snippet editors, and counts what the Files tabs would
   * lose, which the caller asks about in its own question. `everyWindow`:
   * the session windows' Files tabs close too (#167). Resolves to null to
   * stay. `settled` drops the host edits the user discarded: called once the
   * tabs really go, so that a Cancel after this keeps them.
   */
  async function beforeTabsClose(
    doing: string,
    everyWindow: boolean,
  ): Promise<{
    settled: () => void;
    /** Transfers running or waiting (#106). */
    transfers: number;
    /** Files tabs with edited text not saved (#167). */
    edits: number;
  } | null> {
    const settled = await settleUnsaved(hostsWithUnsaved(), doing);
    if (!settled) return null;
    if (!(await settleUnsavedSnippets(snippetsWithUnsaved(), doing)))
      return null;
    const remote = everyWindow
      ? await filesInSessionWindows()
      : { transfers: 0, edits: 0 };
    return {
      settled,
      transfers: activeTransfers() + remote.transfers,
      edits: unsavedEdits() + remote.edits,
    };
  }

  /** Closing the main window while sessions are live (#88), transfers
   * (#106) or jobs (#124) run, waiting for the user's answer. */
  let quitting = $state<{
    live: number;
    elsewhere: number;
    transfers: number;
    jobs: number;
    edits: number;
    descriptions: string[];
    forms: string[];
  } | null>(null);

  /** How long closing waits for the edits, and the changes of the
   * preferences, not yet sent to the shell, which
   * waits by itself for the ones it has: a save goes out once the one
   * before is written (#494). */
  const SAVES_WAIT_MS = 5000;

  // Closing the main window (its Close button, Alt+F4, the taskbar) closes
  // every window and every session, and cancels every job (#124): asked
  // once if a session is opening or connected in any window, a transfer or
  // a job runs or something typed is not saved, else at once.
  let savingFields = false;
  void getCurrentWindow().onCloseRequested(async (event) => {
    event.preventDefault();
    // The question about comments is of an edit not saved yet: answered
    // first, also if it came of the field committed here.
    if (quitting || savingFields || lostComments.current) return;
    // Unsaved host edits first (#10): Cancel keeps the window open. A
    // field being typed in is committed first, so that it is asked about,
    // and has the keys again after Cancel.
    const failedBefore = failedEdits();
    const askedBefore = commentQuestions();
    const notSaved = () =>
      lostComments.current !== null || failedEdits() !== failedBefore;
    /** Why the window stays open: an edit that worked after the one that
     * failed took its reason away. */
    const sayWhy = () => {
      if (failedEdits() !== failedBefore)
        inventory.editError ??= failedEditReason(failedBefore);
    };
    const keys = keysNow();
    (document.activeElement as HTMLElement | null)?.blur?.();
    await tick();
    keys.giveBack();
    // Waited for before anything is asked, so that "Close all" closes at
    // once and Cancel leaves everything open. One that could not be saved
    // keeps the window open, and it is said why; so does one that asks
    // about comments, however it is answered and however soon (#650).
    savingFields = true;
    await Promise.all([
      leftFieldsSaved(SAVES_WAIT_MS),
      preferencesSaved(SAVES_WAIT_MS),
    ]);
    savingFields = false;
    if (notSaved() || commentQuestions() !== askedBefore) {
      sayWhy();
      return;
    }
    const losing = await beforeTabsClose(`closing ${name}`, true);
    if (!losing) return;
    const { transfers, edits } = losing;
    const elsewhere = await liveInSessionWindows();
    const live = liveSessions + elsewhere;
    // Jobs of every workspace: the shell keeps them all.
    const jobs = runningCount() + runningCount(true);
    // Asked to close twice while it waited: one question.
    if (quitting || notSaved()) {
      sayWhy();
      return;
    }
    // One that changed on disk is the user's to choose: asked about, as the
    // choice may be out of sight.
    const descriptions = unsavedDescriptions();
    // Neither are the forms that no question above is about.
    const forms = unsavedForms();
    const lost = descriptions.length + forms.length;
    if (live + transfers + jobs + edits + lost === 0) await closeMainWindow();
    else
      quitting = {
        live,
        elsewhere,
        transfers,
        jobs,
        edits,
        descriptions,
        forms,
      };
  });

  // Changes from outside the app (a git pull) show without a restart. The
  // window lives as long as the app, so the listener is never removed.
  void onWorkspaceChanged(workspaceChanged);

  /** With a vault, it is unlocked before the workspace opens. */
  let vaultLocked = $state(false);
  /** Whether unlocking reopens the last workspace: not when the vault
   * locks while the app runs (its missing file put back, #98). */
  let reopenAfterUnlock = true;

  function reopenWorkspace() {
    restoreWorkspace().then(setWorkspace, (error) => {
      inventory.openError = `Could not reopen the last workspace: ${error}`;
    });
  }

  // Lock and unlock, in any window, show in the status line (#96); the
  // idle lock counts from this window's input too.
  void followProfiles();
  followUserInput();

  vaultStatus().then(
    (status) => {
      if (status === "locked") vaultLocked = true;
      else reopenWorkspace();
    },
    () => reopenWorkspace(),
  );

  /**
   * Switches to the workspace `open` opens. If sessions to hosts of the
   * open workspace are live, the user first chooses to keep them (they stay
   * in their tabs) or close them (their tabs close once the other workspace
   * opened). Resolves to why it did not open, or null.
   */
  async function switchWorkspace(
    open: () => Promise<WorkspaceView>,
  ): Promise<string | null> {
    chosenLast += 1;
    const current = inventory.workspace;
    // The keys go back to the terminal at the end unless moved meanwhile.
    let mark = keyMark();
    // Unsaved host edits are of this workspace (#10), and the snippet
    // editors and Files tabs close with it, in session windows too.
    const losing = await beforeTabsClose("opening another workspace", true);
    if (!losing) return null;
    const { transfers, edits } = losing;
    const tabs = current
      ? Object.keys(sessions)
          .map(Number)
          .filter((tab) => sessions[tab].workspace === current.root)
      : [];
    const live = tabs.filter((tab) => tabState(tab) !== "disconnected");
    // Those in session windows are asked about alike (#88).
    const elsewhere = current ? await liveInSessionWindows(current.root) : 0;
    let choice: "keep" | "close" | "cancel" = "keep";
    const forms = unsavedForms();
    if (
      current &&
      live.length + elsewhere + transfers + edits + forms.length > 0
    ) {
      choice = await new Promise((decide) => {
        switching = {
          from: current.tree.name,
          live: live.length + elsewhere,
          elsewhere,
          transfers,
          edits,
          forms,
          decide,
        };
      });
      switching = null;
      mark = keyMark();
      if (choice === "cancel") return null;
    }
    let next;
    try {
      // An edit of this one still waiting would be refused in the next.
      await hostSavesDone();
      next = await open();
    } catch (error) {
      return String(error);
    }
    // Reopening the same workspace leaves everything where it is.
    const left = current && next.root !== current.root ? current.root : null;
    const closing = left === null ? [] : closingWithWorkspace();
    if (choice === "close" && left !== null) {
      for (const tab of tabs)
        await edit({ kind: "closeTab", tab }, undefined, false);
      await closeWorkspaceSessionsElsewhere(left).catch((error) => {
        inventory.editError = `Cannot close the sessions in session windows: ${error}`;
      });
    }
    // The Files tabs of session windows name hosts of the workspace left:
    // they close whatever was chosen about the sessions (#167).
    if (left !== null)
      await closeSessionWindowFiles().catch((error) => {
        inventory.editError = `Cannot close the Files tabs in session windows: ${error}`;
      });
    losing.settled();
    if (left !== null) {
      // Saved or discarded above; what is left belongs to no host now.
      revertAll();
      for (const tab of closedTabs)
        await edit({ kind: "closeTab", tab }, undefined, false);
      // Until here the page showed the workspace left, and could open a
      // form for it: nothing is waited for from here on.
      const closed = [...new Set([...closing, ...closingWithWorkspace()])];
      closeLeftBehind();
      leftBehind.current =
        closed.length > 0 ? { left, opened: next.root, closed } : null;
    }
    setWorkspace(next);
    inventory.openError = null;
    switcher = false;
    requestKeys(mark);
    return null;
  }

  /** What closes with the workspace shown, as the notice names it. */
  function closingWithWorkspace(): string[] {
    const closing: string[] = [];
    if (closedTabs.length === 1)
      closing.push(`the closed tab ${sessions[closedTabs[0]].name}`);
    else if (closedTabs.length > 1)
      closing.push(`${closedTabs.length} closed tabs`);
    // The connect view shows in the active pane alone.
    if (activePane?.active === null) {
      if (view.kind === "prompt")
        closing.push(`the login form of ${view.host.name}`);
      if (view.kind === "moved")
        closing.push(`the question about the address of ${view.host.name}`);
    }
    if (asking) closing.push(`the question about the snippet ${asking.name}`);
    if (lostComments.current)
      closing.push(
        `the question whether ${lostWords(lostComments.current.lost)} may go`,
      );
    return [...closing, ...openForms()];
  }

  /**
   * Closes what was made for the workspace just left (#518), once the
   * closed tabs of its restored layout are: the login form in the connect
   * view, the question or the menu open. They name hosts and logins that
   * the one opened can have too, for other devices. The forms of the side
   * view and of the Platforms and Highlight rules tabs start afresh as it
   * shows (`{#key}`); the core refuses what slips through.
   */
  function closeLeftBehind() {
    view = { kind: "quick" };
    asking = null;
    tabMenu = null;
    savingLayout = null;
    inventory.dialog = null;
    inventory.palette = false;
    letNoneGo();
    forgetProfiles();
  }

  /**
   * Opens the folder at `path` as a workspace, from the welcome view or the
   * workspaces (a known one, or one chosen or typed). The core says what it
   * holds first (#131): a folder of other things would become a workspace,
   * with a file written into it, so the user is asked; nothing is written
   * before the answer, nor after Cancel. Resolves as `switchWorkspace`.
   */
  async function openFolder(path: string): Promise<string | null> {
    const mine = ++chosenLast;
    let kind;
    try {
      kind = await folderKind(path);
    } catch (error) {
      return String(error);
    }
    // Another one was chosen while this folder was looked at (#494).
    if (mine !== chosenLast) return null;
    if (kind === "other") {
      const yes = await new Promise<boolean>((decide) => {
        adopting = { path, decide };
      });
      adopting = null;
      if (!yes) return null;
    }
    return switchWorkspace(() => openWorkspace(path, kind === "other"));
  }

  /** Quick connect over SSH or telnet, without an inventory host (#132). */
  function quickConnect(target: QuickConnectTarget) {
    if (target.protocol === "telnet") {
      connect(
        { kind: "quickTelnet", ...target },
        target.host,
        `telnet ${target.host}:${target.port}`,
      );
    } else {
      connect(
        { kind: "quick", ...target },
        target.host,
        `${target.username}@${target.host}:${target.port}`,
      );
    }
  }

  /** The hosts of the open workspace quick connect can go through: the
   * ones that are not set to another protocol than SSH themselves (the
   * core refuses one that inherits it). */
  const quickJumpHosts = $derived(
    inventory.workspace
      ? allHosts(inventory.workspace.tree)
          .filter((host) => (host.settings.protocol ?? "ssh") === "ssh")
          .map((host) => ({ id: host.id, name: host.name }))
      : [],
  );

  /** "Save as host…" for a quick session, when a workspace is open to take
   * the host (#132). */
  function saveAsHostOf(session: OpenSession) {
    const source = session.source;
    if (!inventory.workspace || source.kind !== "target") return undefined;
    const target = source.target;
    if (target.kind !== "quick" && target.kind !== "quickTelnet")
      return undefined;
    return () =>
      saveQuickHost(
        targetFolder(),
        target.host,
        {
          address: target.host,
          protocol: target.protocol,
          port: target.port,
          jumpHost: target.jumpHost,
          legacyCrypto: target.kind === "quick" && target.legacyCrypto,
          terminalType: target.terminalType,
        },
        target.workspace,
      );
  }

  /** A serial console on `port`, without an inventory host. */
  function quickSerial(port: string, parameters: SerialParameters) {
    connect(
      { kind: "quickSerial", port, parameters },
      port,
      `${port} (${parameters.baudRate} ${parameters.dataBits}${parameters.parity[0].toUpperCase()}${parameters.stopBits})`,
    );
  }

  /** A shell on this computer (#22): `shell` is the id of one it lists,
   * null the one the preference names. No workspace is needed. */
  function localShell(shell: string | null = null) {
    connect({ kind: "local", shell }, "Local shell", "Local shell");
  }

  /** Opens a session in a new tab of the active pane. `mark`: when the
   * user asked, if that was before an await (#141). */
  function connect(
    target: ConnectTarget,
    name: string,
    title: string,
    profileLogin?: { host: Host; username: string },
    mark?: number,
    together?: number,
  ) {
    const hostId = "id" in target ? target.id : null;
    const workspace = "id" in target ? target.workspace : null;
    const shown = inventory.workspace;
    const host =
      hostId && shown && shown.root === workspace
        ? findHost(shown.tree, hostId)
        : null;
    if (hostId !== null) connectedTo(workspace, hostId);
    askForKeys(mark);
    void edit(
      {
        kind: "openTab",
        saved: savedOf(target, name) ?? undefined,
        workspace,
      },
      (tab) => {
        sessions[tab] = {
          source: { kind: "target", target, name, title, together },
          name,
          title,
          address: host ? addressBesides(host, title) : null,
          jumpHost: null,
          hostId,
          workspace,
          safety: (hostId ? hostSafety(hostId) : null) ?? NO_SAFETY,
          role: hostId ? hostRole(hostId) : null,
          profileLogin,
        };
        // What was asked about this host is answered: an empty pane must
        // not show it again once the tab is closed.
        if (
          view.kind !== "quick" &&
          view.host.id === hostId &&
          view.workspace === workspace
        )
          view = { kind: "quick" };
        // Serial and a local shell never go through one (`throughJumpHost`).
        if (hostId && workspace !== null && throughJumpHost(target)) {
          resolveSettings(workspace, { kind: "host", id: hostId }).then(
            (settings) => {
              const jump = jumpHostOf(hostId, settings);
              if (sessions[tab]) sessions[tab].jumpHost = jump;
            },
            () => {
              // The header then names no jump host; connecting says more.
            },
          );
        }
      },
      false,
    );
  }

  /**
   * Moves `tab`'s session to a window of its own (#84), or into the open
   * session window `into` (#85), unless its terminal refuses now (a
   * question or a paste would be lost). A new window is sized so that its
   * terminal keeps its columns and rows.
   */
  async function openInWindow(
    tab: TabId,
    into: number | null = null,
    at: Point | null = null,
  ) {
    const terminal = terminals[tab];
    const place = placement.get(tab);
    const rect = place ? rects[place.pane] : undefined;
    if (!terminal || !sessions[tab] || !rect) return;
    if (terminal.moveRefusal() !== null) return;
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
      forgetClosedTabs();
    } catch (error) {
      await terminal.takeBack().catch(() => {});
      inventory.editError = `The session could not move to a window of its own: ${error}`;
    }
  }

  /** Tabs dragged out of this window (#209): the same move. */
  const dragOut = new TabDragOut({
    refusal: (tab) =>
      dragRefusal(
        sessions[tab] && { closed: !!sessions[tab].restored },
        terminals[tab],
      ),
    move: (tab, into, at) => void openInWindow(tab, into, at),
    say: (why) => (inventory.editError = why),
  });
  followTabDrags();

  /** What the window holds about `tab`'s session that a move would lose. */
  function windowQuestionOf(tab: TabId): string | null {
    if (asking?.tab === tab)
      return "Not while the snippet's variables are asked";
    if (groupPasteQuestion?.tab === tab)
      return "Not while a question about the session is open";
    return null;
  }

  // A session docked back from its window, or taken from a window that
  // died (without its earlier output), gets a tab here (#84), shown as
  // the app's record of it says.
  void onSessionArrived((arrived) => {
    const record = arrived.record;
    const name = record?.name ?? `Session ${arrived.session}`;
    sessions[arrived.tab] = {
      source: {
        kind: "adopt",
        id: arrived.session,
        snapshot: arrived.snapshot,
      },
      name,
      title: record?.title ?? name,
      address: record?.address ?? null,
      jumpHost: record?.jumpHost ?? null,
      hostId: record?.host ?? null,
      workspace: record?.workspace ?? null,
      safety: record?.safety ?? NO_SAFETY,
      role: record?.role ?? null,
    };
    const place = arrived.at && dropPlace(arrived.at, null);
    adopt(arrived.layout);
    requestKeys();
    // Dragged here (#209): to the pane and place it was dropped at.
    if (place) void edit({ kind: "placeArrived", tab: arrived.tab, ...place });
  });

  // The closed tabs of a session window that died, or that could not be
  // opened (#233), come here as they were.
  void onClosedArrived(({ closed, layout: shown }) => {
    for (const restored of closed.tabs) {
      if (sessions[restored.tab]) continue;
      const session = closedSession(restored, closed.workspace);
      if (session) sessions[restored.tab] = session;
    }
    adopt(shown);
    // An older layout than the one shown: some may be gone by now.
    forgetClosedTabs();
  });

  // A session window whose page stopped answering (#120), as the shell
  // tells it: offered to bring its sessions here, until it answers again,
  // is closed, or the user chooses to wait.
  let notAnswering = $state<NotAnswering[]>([]);
  void onSessionWindowAnswering((window, answers) => {
    const others = notAnswering.filter((each) => each.window !== window.window);
    notAnswering = answers ? others : [...others, window];
  });
  /** Those still open: one closed or taken back is no longer asked about. */
  const hungWindows = $derived(
    notAnswering.filter((each) =>
      sessionWindows.list.some((open) => open.window === each.window),
    ),
  );
  let takeBackError = $state<string | null>(null);

  async function takeBack(window: number) {
    notAnswering = notAnswering.filter((each) => each.window !== window);
    takeBackError = null;
    try {
      await takeBackSessions(window);
    } catch (error) {
      takeBackError = String(error);
    }
  }

  /** Opens a second session like `original`'s (core session `id`) in a
   * new tab beside it. */
  function duplicate(original: TabId, id: number) {
    const session = sessions[original];
    if (!session) return;
    void edit({ kind: "openTabBeside", tab: original }, (tab) => {
      sessions[tab] = { ...session, source: { kind: "duplicate", of: id } };
    });
  }

  /** Closes the tab and shows the quick-connect form in its place. */
  async function dismiss(tab: TabId) {
    view = { kind: "quick" };
    await edit({ kind: "dismissTab", tab });
  }

  /** Shows the connect view (with `next`) in the active pane. `ask`: as
   * for `edit`. */
  async function showConnectView(next: View, ask = true) {
    view = next;
    if (layout)
      await edit(
        { kind: "showConnectView", pane: layout.activePane },
        undefined,
        ask,
      );
  }

  // The profiles a workspace names change with its files, and each
  // workspace has its own.
  $effect(() => {
    if (inventory.workspace) void refreshProfiles();
  });

  /**
   * Connects to an inventory host over `protocol` (null: its own protocol
   * setting): by telnet at once (the device asks for the login in the
   * terminal); otherwise at once with its credential profile, else after
   * asking for credentials (or for the profile to set up).
   *
   * `together` (one of several hosts at once, #147, and when they were
   * asked for, #488): the selection stays, and a host whose credentials
   * would have to be asked is not opened and not asked about (one connect
   * view cannot hold several); the answer is false then.
   * `workspace`: the one the host is in, by its root.
   */
  async function prompt(
    host: Host,
    protocol: Protocol | null = null,
    together: number | null = null,
    workspace: WorkspaceRoot = workspaceHere(),
  ): Promise<boolean> {
    // Several at once: nothing is selected, and nothing asked for here.
    const quiet = together !== null;
    if (!quiet) select({ kind: "host", id: host.id });
    const mark = keyMark();
    let login;
    try {
      login = await hostLogin(workspace, host.id, protocol);
    } catch (error) {
      // The profiles cannot be read (the keychain refused, say): say so,
      // and let the user log in by hand meanwhile.
      inventory.editError = `Cannot read the credential profiles: ${error}`;
      login = { kind: "prompt" } as const;
    }
    // Another workspace opened meanwhile: nothing is asked for a host it
    // does not have, or has as another device (#518).
    if (leftMeanwhile(workspace, host.name)) return false;
    // Asked for while an edit was still being written that renamed, moved or
    // deleted it (#494); several at once are counted.
    const tree = inventory.workspace?.tree;
    if (tree && !findHost(tree, host.id)) {
      if (!quiet)
        inventory.editError = `${host.name} was renamed, moved or deleted meanwhile. Open it from the list again.`;
      return false;
    }
    if (login.kind === "unreadable") {
      // Nothing to log in to (#620); several at once are counted.
      if (!quiet)
        inventory.editError = `Cannot connect ${host.name}: ${login.reason}`;
      return false;
    }
    if (login.kind === "moved") {
      // Several at once: not opened, and not asked about here.
      if (quiet) return false;
      void showConnectView({
        kind: "moved",
        workspace,
        host,
        protocol,
        changes: login.changes,
      });
      return true;
    }
    const connection = hostConnection(workspace, host, login);
    if (connection) {
      const { target, title, username } = connection;
      connect(
        target,
        host.name,
        title,
        username === null ? undefined : { host, username },
        mark,
        together ?? undefined,
      );
      return true;
    }
    if (quiet) return false;
    const missingProfile = login.kind === "notSetUp" ? login.profile : null;
    // The form takes the keyboard only where the user left it.
    askForKeys(mark);
    void showConnectView(
      {
        kind: "prompt",
        workspace,
        host,
        protocol,
        missingProfile,
        withheld: login.kind === "withheld" ? withheldText(login) : undefined,
      },
      false,
    );
    return true;
  }

  /** Whether another workspace than `workspace` is open, where `what` is
   * another device or none (#518); it is said then. */
  function leftMeanwhile(workspace: WorkspaceRoot, what: string): boolean {
    const shown = inventory.workspace?.root ?? null;
    if (shown === workspace) return false;
    inventory.editError = belongsElsewhere(what, workspace, shown);
    return true;
  }

  /** Opens the session's host's Files tab: an SSH session to a host of
   * the open workspace (#103). */
  function filesOf(session: OpenSession) {
    const id = liveHost(session);
    if (id === null || !inventory.workspace) return undefined;
    return () => openFiles(id);
  }

  /** Opens the details sheet on the session's host, if it is in the open
   * workspace. */
  function detailsOf(session: OpenSession) {
    const id = liveHost(session);
    if (id === null || !inventory.workspace) return undefined;
    return () => showDetails({ kind: "host", id });
  }

  /**
   * For a session logging in with a profile: asks for a password instead,
   * after the profile (its SSH agent, or its security key) could not log in.
   */
  function passwordLogin(tab: TabId, session: OpenSession) {
    const { profileLogin: login, workspace } = session;
    // Its host can only be reached through its own workspace.
    if (!login || workspace === null || liveHost(session) === null)
      return undefined;
    return async (reason: string) => {
      await dismiss(tab);
      if (leftMeanwhile(workspace, login.host.name)) return;
      view = {
        kind: "prompt",
        workspace,
        host: login.host,
        // Only SSH sessions log in with an agent or a key.
        protocol: "ssh",
        missingProfile: null,
        fallback: { reason, username: login.username },
      };
    };
  }

  /**
   * Opens the session's host through the system's ssh client when the
   * app's own SSH could not negotiate with it (#27): this tab goes, a
   * local shell running `ssh` replaces it, marked insecure. Only for a
   * host of the open workspace.
   */
  function systemSsh(tab: TabId, session: OpenSession) {
    const { workspace } = session;
    const id = liveHost(session);
    const tree = inventory.workspace?.tree;
    const host = id !== null && tree ? findHost(tree, id) : null;
    if (!host || workspace === null) return undefined;
    return async () => {
      await dismiss(tab);
      connect(
        { kind: "systemSsh", workspace, id: host.id },
        host.name,
        `${host.name} (system ssh)`,
      );
    };
  }

  /**
   * Sends the snippet `name` from the Snippets view or the palette to the
   * terminal used last (#86): one in a session window fills it in there,
   * through that terminal's own paste path; else as `sendSnippet`.
   */
  async function sendSnippetFromView(name: string) {
    const target = elsewhere;
    if (!target) {
      await sendSnippet(name);
      return;
    }
    try {
      await sendSnippetTo(workspaceHere(), target, name);
    } catch (error) {
      inventory.editError = `Cannot send ${name} to ${target.name}: ${error}`;
    }
  }

  // A session window asks for something only this window has (#86): the
  // details sheet on a session's host, or the password login after its
  // SSH agent did not work. Only for a host of the open workspace.
  void onMainWindowRequest(async (request) => {
    const { workspace } = request;
    // Asked before another workspace opened: its host of that id is
    // another device (#518).
    if (leftMeanwhile(workspace, request.record?.name ?? request.host)) return;
    const tree = inventory.workspace?.tree;
    const host = tree && findHost(tree, request.host);
    if (!host) {
      inventory.editError = `${request.record?.name ?? "The session"}: its host is not in the open workspace.`;
      return;
    }
    if (request.kind === "details") {
      showDetails({ kind: "host", id: host.id });
      return;
    }
    // A session window's failed tab (#129): the system ssh tab opens
    // here; that window closes its own tab.
    if (request.kind === "systemSsh") {
      connect(
        { kind: "systemSsh", workspace, id: host.id },
        host.name,
        `${host.name} (system ssh)`,
      );
      return;
    }
    // From a session window's palette (#88): a host whose credentials are
    // asked here.
    if (request.kind === "connect") {
      await prompt(host);
      return;
    }
    let username: string | null = null;
    let withheld: string | undefined;
    try {
      const login = await hostLogin(workspace, host.id, "ssh");
      if (login.kind === "profile") username = login.username;
      if (login.kind === "withheld") withheld = withheldText(login);
    } catch {
      // The profiles cannot be read: log in by hand.
    }
    if (leftMeanwhile(workspace, host.name)) return;
    await showConnectView({
      kind: "prompt",
      workspace,
      host,
      protocol: "ssh",
      missingProfile: null,
      withheld,
      fallback:
        username === null ? undefined : { reason: request.reason, username },
    });
  });

  /**
   * Sends the snippet `name` to the session of `tab` (the active pane's by
   * default): the core fills in its variables from the session's host and
   * `answers`; for any still without a value the user is asked first. The
   * lines go through the terminal's paste path, one by one. `group`:
   * whether it goes to the multi-send group, decided when it is first sent
   * (#123): a snippet begun outside the group stays the tab's, and one
   * begun in it is the group's. `workspace`: the one whose snippet it is,
   * by its root, likewise.
   */
  async function sendSnippet(
    name: string,
    answers: Record<string, string> = {},
    tab: TabId | null = snippetTab,
    group: boolean = tab !== null && inGroup(tab),
    workspace: WorkspaceRoot = workspaceHere(),
  ) {
    const session = tab === null ? undefined : sessions[tab];
    if (tab === null || !session || states[tab] !== "connected") {
      inventory.editError = `Cannot send ${name}: no connected session.`;
      return;
    }
    if (group) {
      await sendSnippetToGroup(workspace, name, answers, tab);
      return;
    }
    const mark = keyMark();
    let expansion;
    try {
      // A host of another workspace gives no values: all are asked for.
      expansion = await expandSnippet(
        workspace,
        name,
        liveHost(session),
        answers,
      );
    } catch (error) {
      inventory.editError = `Cannot send ${name}: ${error}`;
      return;
    }
    if (expansion.kind === "missing") {
      asking = {
        tab,
        name,
        names: expansion.names,
        group: false,
        workspace,
      };
      return;
    }
    if (expansion.kind === "steps") {
      // Run on this session alone, the device waited for (#23).
      // A run that started gives null: only a missing pane is a refusal
      // (`??` took the null for one, and every run said it could not start).
      const terminal = terminals[tab];
      const refused = terminal
        ? await terminal.runSteps(workspace, name, answers)
        : "the session is no longer connected";
      if (refused) inventory.editError = `Cannot run ${name}: ${refused}.`;
      return;
    }
    const text = expansion.lines.map((line) => `${line}\n`).join("");
    if (!terminals[tab]?.sendText(text)) {
      inventory.editError = `Cannot send ${name}: the session is no longer connected.`;
      return;
    }
    requestKeys(mark);
  }

  /**
   * Sends the snippet `name` to every connected member of the multi-send
   * group, as sent from `tab` (#36): the core fills it with each member's
   * own host values (a member without a live host gets only the answers);
   * variables some member lacks are asked once, for all. Then it goes
   * through the group's paste path.
   */
  async function sendSnippetToGroup(
    workspace: WorkspaceRoot,
    name: string,
    answers: Record<string, string>,
    tab: TabId,
  ) {
    const mark = keyMark();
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
    } catch (error) {
      inventory.editError = `Cannot send ${name}: ${error}`;
      return;
    }
    if (expansion.kind === "missing") {
      asking = {
        tab,
        name,
        names: expansion.names,
        group: true,
        workspace,
      };
      return;
    }
    groupPaste.pasteEach(tab, receiving, expansion.texts);
    requestKeys(mark);
  }

  /** The window's shortcuts, by what they do. The ones the user can move
   * (#24, `SHORTCUT_ACTIONS`) and the keys that send a snippet go by the
   * chord; the rest have fixed keys. */
  function shortcut(event: KeyboardEvent): (() => void) | null {
    const tab = layout ? (activePane?.active ?? null) : null;
    {
      const { shortcuts, snippetKeys, keymap, keymapResolved } =
        preferences.current;
      const reserved = reservedKeys.list.map((each) => each.chord);
      const inForce = activeKeys(keymap, keymapResolved);
      // The user's own mapping wins over the app's default keys (#101).
      const connected =
        tab !== null && !!sessions[tab] && states[tab] === "connected";
      const mapped = dispatchMapped(
        event,
        keymap,
        keymapResolved,
        reserved,
        connected,
      );
      // A key typed in a text field outside the terminal, or with no
      // session to send to, is not the mapping's.
      if (mapped.kind === "pass") return null;
      // One press, one send: a held key sends nothing more (and does not
      // reach the device either).
      if (mapped.kind === "swallow") return () => {};
      if (mapped.kind === "type") {
        const chunks = mapped.chunks;
        return () => void terminals[tab!]?.typeKeys(chunks);
      }
      // A line with its Enter is a paste (#341): the paste path and its
      // gates (production, the guard, the group's one question).
      if (mapped.kind === "paste") {
        const { text, chord } = mapped;
        return () => void terminals[tab!]?.pasteKeys(text, chord);
      }
      if (mapped.kind === "snippet") {
        const name = mapped.name;
        return () => void sendSnippet(name, {}, tab!);
      }
      if (mapped.kind === "break")
        return () => void terminals[tab!]?.sendBreakKey();
      const bound =
        mapped.kind === "action"
          ? { action: mapped.id, snippet: null }
          : bindingOf(event, shortcuts, snippetKeys, reserved, inForce);
      switch (bound.action) {
        case "quick-open":
          return inventory.workspace ? () => (inventory.palette = true) : null;
        case "switch-tab":
          return () => (switcher = true);
        case "close-tab":
          return tab === null ? null : () => closeTab(tab);
        case "toggle-group":
          return tab === null ? null : () => toggleGroup(tab);
        case "open-in-window":
          // The active session, if it may move now.
          return tab === null || !sessions[tab]
            ? null
            : () => void openInWindow(tab);
        case "toggle-side-view":
          return () => toggleSideView();
        case "preferences":
          return () => openViewTab({ view: "preferences", subject: null });
        case "edit-host":
          return selectedHost() ? () => openViewTab(HOST_EDITOR) : null;
        case "details":
          if (inventory.details) return closeDetails;
          return inventory.selected ? () => showDetails() : null;
        case "command-window":
          return toggleCommandWindow;
        case "send-next-key":
          // Pressed again while armed, it cancels.
          if (nextKey !== null) return () => (nextKey = null);
          return connected && !typingElsewhere(event)
            ? () => (nextKey = tab)
            : null;
      }
      const snippet = bound.snippet;
      if (snippet !== null) {
        // A key with no session to send to is the terminal's own.
        if (tab === null || !sessions[tab] || states[tab] !== "connected")
          return null;
        // One press, one send: a held key sends nothing more (and does not
        // reach the device either).
        if (event.repeat) return () => {};
        return () => void sendSnippet(snippet, {}, tab);
      }
    }
    if (!event.ctrlKey || event.altKey || event.metaKey) return null;
    // By position too, so that letters work on any keyboard layout.
    const letter = (name: string) => typedLetter(event, name);
    if (
      event.key === "Tab" ||
      event.key === "PageDown" ||
      event.key === "PageUp"
    ) {
      const forward =
        event.key === "PageDown" || (event.key === "Tab" && !event.shiftKey);
      if (event.key !== "Tab" && event.shiftKey) {
        // Ctrl+Shift+PageUp/PageDown: moves the tab.
        return tab === null
          ? null
          : () =>
              void edit({ kind: "moveTabBy", tab, offset: forward ? 1 : -1 });
      }
      return () => void edit({ kind: forward ? "nextTab" : "previousTab" });
    }
    // Each side view: Ctrl+Shift and a letter no terminal program needs.
    const chosen = event.shiftKey
      ? SIDE_VIEWS.find((each) => letter(each.key))
      : undefined;
    if (chosen) return () => selectView(chosen.view);
    return null;
  }

  /** The terminal font size: Ctrl+= (or Ctrl++), Ctrl+-, Ctrl+0. These work
   * with dialogs open too (the page itself never zooms). */
  function zoomShortcut(event: KeyboardEvent): (() => void) | null {
    if (!event.ctrlKey || event.altKey || event.metaKey) return null;
    if (
      event.code === "Equal" ||
      event.code === "NumpadAdd" ||
      event.key === "+" ||
      event.key === "="
    ) {
      return () => void zoomFont("in");
    }
    if (event.shiftKey) return null;
    if (
      event.code === "Minus" ||
      event.code === "NumpadSubtract" ||
      event.key === "-"
    ) {
      return () => void zoomFont("out");
    }
    if (event.code === "Digit0" || event.code === "Numpad0") {
      return () => void zoomFont("reset");
    }
    return null;
  }

  /** Whether a press is a key of "send the next key as it is". */
  function shortcutIsNextKey(event: KeyboardEvent): boolean {
    const { shortcuts, snippetKeys, keymap, keymapResolved } =
      preferences.current;
    const reserved = reservedKeys.list.map((each) => each.chord);
    const mapped = mappedKey(event, keymap, keymapResolved, reserved);
    if (mapped)
      return (
        mapped.action.kind === "action" && mapped.action.id === "send-next-key"
      );
    return (
      bindingOf(
        event,
        shortcuts,
        snippetKeys,
        reserved,
        activeKeys(keymap, keymapResolved),
      ).action === "send-next-key"
    );
  }

  // "Send the next key as it is" ends when the window loses its focus or a
  // click moves the focus: Escape cannot cancel it, as Escape may be the
  // key to send.
  function cancelNextKey() {
    nextKey = null;
  }

  $effect(() => {
    if (nextKey === null) return;
    const tab = nextKey;
    if (!stillArmed(tab, activePane?.active, states[tab])) nextKey = null;
  });

  // Shortcuts work from anywhere, the terminal included, so they are caught
  // before the focused element sees them.
  function onkeydowncapture(event: KeyboardEvent) {
    // The unlock screen takes every key.
    if (vaultLocked) return;
    // A binding field in Preferences records the chord pressed in it, even
    // one that is bound already (which would otherwise run).
    if ((event.target as HTMLElement | null)?.closest?.("[data-chord-capture]"))
      return;
    const busy =
      inventory.dialog ||
      inventory.palette ||
      lostComments.current ||
      unsavedQuestion.current ||
      savingLayout !== null ||
      vaultAsked ||
      switcher ||
      tftpPanel ||
      sftpPanel ||
      ftpPanel ||
      closingJumps.asked !== null ||
      switching ||
      replacing ||
      adopting ||
      quitting ||
      closingFiles !== null ||
      closingForm !== null ||
      joining ||
      closing !== null;
    if (nextKey !== null) {
      // The press that comes after "send the next key as it is" goes to the
      // terminal marked raw, unless it is the key that arms it (a second
      // press cancels), the focus is not in that terminal, or something is
      // asking a question.
      const step = armedStep(
        event,
        nextKey,
        activePane?.active ?? null,
        !!busy,
        shortcutIsNextKey(event),
      );
      if (step === "raw") {
        nextKey = null;
        markRawKey(event);
        return;
      }
      if (step === "swallow") {
        // A held arming key neither cancels nor arms twice.
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      if (step === "cancel") nextKey = null;
    }
    const action = zoomShortcut(event) ?? (busy ? null : shortcut(event));
    if (!action) return;
    event.preventDefault();
    event.stopPropagation();
    action();
  }
</script>

<svelte:window
  {onkeydowncapture}
  onmousedowncapture={cancelNextKey}
  onblur={cancelNextKey}
  bind:innerWidth={windowWidth}
/>

<div class="window">
  <div class="layout" style:grid-template-columns={columns}>
    <ActivityRail
      view={sideView}
      folded={!leftShown}
      problems={inventory.workspace?.problems.length ?? 0}
      missingProfiles={profiles.view.missing.length}
      onselect={selectView}
      onpreferences={() => openViewTab({ view: "preferences", subject: null })}
    />
    {#if leftShown}
      <aside
        class="side-view"
        data-side-view={sideView}
        bind:offsetWidth={shownLeft}
      >
        <!-- Shown afresh for another workspace (#518): its forms, menus and
             lists are for the one they were opened in. -->
        {#key inventory.workspace?.root}
          {#if sideView === "hosts"}
            <div class="hosts-area" class:under-sheet={detailsShown}>
              <HostsView
                onopen={() => (switcher = true)}
                onconnect={prompt}
                ondetails={showDetails}
              />
            </div>
            {#if detailsShown}
              <DetailsSheet
                {host}
                {folder}
                onconnect={prompt}
                onclose={closeDetails}
              />
            {/if}
          {:else if sideView === "snippets"}
            <SnippetsView
              target={snippetTarget}
              onsend={(snippet) => void sendSnippetFromView(snippet)}
            />
          {:else if sideView === "jobs"}
            <JobsSideView />
          {:else if sideView === "credentials"}
            <CredentialsView />
          {:else}
            <BackupsView />
          {/if}
        {/key}
      </aside>
    {/if}

    <section class="centre" bind:this={panesArea.area}>
      {#if layout}
        <PaneView
          node={layout.root}
          activePane={layout.activePane}
          several={panes.length > 1}
          {handlers}
        />
        {#each Object.entries(sessions) as [key, session] (key)}
          {@const tab = Number(key)}
          {@const place = placement.get(tab)}
          {@const rect = place ? rects[place.pane] : undefined}
          {@const shown = !!place?.shown && rect !== undefined}
          {@const focused = shown && place?.pane === layout.activePane}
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
              // Focus is already where the user put it (perhaps a question
              // over this pane): no focus request, which would hand the
              // keys back to the pane active until then. While an edit is
              // on its way, `focused` may be out of date (#141): sent
              // anyway, so the last focus decides the active pane.
              if (place && (!focused || (pendingEdits > 0 && !givingKeys())))
                void edit({ kind: "activate", tab }, undefined, false);
              void terminalUsed(tab);
            }}
          >
            {#if session.restored}
              <ClosedTab
                name={session.name}
                address={session.address}
                environment={safetyOf(session).environment}
                production={session.restored.production}
                {focused}
                onconnect={(production) =>
                  void connectClosed([tab], { tab, production })}
              />
            {:else}
              <TerminalSession
                bind:this={terminals[tab]}
                source={session.source}
                {tab}
                groupSize={inGroup(tab) ? layout.groupSize : null}
                ontogglegroup={() => toggleGroup(tab)}
                onendgroup={() =>
                  void edit({ kind: "endGroup" }, undefined, false)}
                ongrouppaste={(text, key) => groupPaste.paste(tab, text, key)}
                title={session.title}
                address={session.address}
                jumpHost={session.jumpHost}
                workspace={session.workspace}
                onsize={(size) => (sizes[tab] = size)}
                role={roleOf(session)}
                safety={safetyOf(session)}
                name={session.name}
                {shown}
                {focused}
                {focusRequest}
                onstate={(state) => (states[tab] = state.state)}
                onbell={() => ring(tab)}
                onactivity={() => noteActivity(tab, "output")}
                ondismiss={() => dismiss(tab)}
                onduplicate={(id) => duplicate(tab, id)}
                onpasswordlogin={passwordLogin(tab, session)}
                onsystemssh={systemSsh(tab, session)}
                ondetails={detailsOf(session)}
                onsaveashost={saveAsHostOf(session)}
                onfiles={filesOf(session)}
                onsnippets={() => showSnippetsFor(tab)}
                onrecorded={inventory.workspace ? showRecorded : undefined}
                moves={windowMoves(
                  (into) => void openInWindow(tab, into),
                  "Ctrl+Shift+N",
                )}
                windowQuestion={windowQuestionOf(tab)}
                nextKeyArmed={nextKey === tab}
              />
            {/if}
            {#if groupPasteQuestion?.tab === tab}
              {@const question = groupPasteQuestion}
              <PasteConfirm
                text={question.text}
                lineCount={question.lineCount}
                target={session.name}
                environment={question.environment}
                lineDelayMs={0}
                members={question.members}
                scope={question.scope}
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
                target={group ? groupName() : session.name}
                environment={safetyOf(session).environment}
                {names}
                onsend={(answers) => {
                  // Read before clearing `asking`, which these come from.
                  const send = { snippet, tab, group, workspace };
                  asking = null;
                  requestKeys();
                  void sendSnippet(
                    send.snippet,
                    answers,
                    send.tab,
                    send.group,
                    send.workspace,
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
            onfocusin={(event) => {
              if (asksOverItsForm(item.view))
                formKeys.set(item.view, event.target as HTMLElement);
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
            {#if item.view === "preferences"}
              <Lazy
                load={views.loadPreferences}
                props={{
                  shown: place?.shown ?? false,
                  active: place?.shown && place.pane === layout.activePane,
                }}
              />
            {:else if item.view === "job" && item.subject && jobDrafts[item.subject] && inventory.workspace}
              <Lazy
                load={views.loadJobTab}
                props={{
                  subject: item.subject,
                  onclose: (quiet?: boolean) => closeViewTab(item.tab, quiet),
                }}
              />
            {:else if item.view === "run" && item.subject && inventory.workspace}
              <Lazy
                load={views.loadRunView}
                props={{
                  run: item.subject,
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "configs" && item.subject && inventory.workspace}
              <Lazy
                load={views.loadConfigHistory}
                props={{
                  host: item.subject,
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "files" && item.subject && inventory.workspace}
              <Lazy load={views.loadFilesTab} props={{ host: item.subject }} />
            {:else if item.view === "forwards" && item.subject && inventory.workspace}
              <Lazy
                load={views.loadForwardsTab}
                props={{ host: item.subject }}
              />
            {:else if item.view === "tools"}
              <Lazy
                load={views.loadNetworkTools}
                props={{ host: item.subject }}
              />
            {:else if item.view === "csv-import" && inventory.workspace}
              <Lazy
                load={views.loadCsvImport}
                props={{
                  folder: inventory.csvImport ?? "",
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "nornir-import" && inventory.workspace}
              <Lazy
                load={views.loadNornirImport}
                props={{
                  folder: inventory.nornirImport ?? "",
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "ssh-config-import" && inventory.workspace}
              <Lazy
                load={views.loadSshConfigImport}
                props={{
                  folder: inventory.sshConfigImport ?? "",
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if (item.view === "securecrt-import" || item.view === "mobaxterm-import" || item.view === "putty-import") && inventory.workspace}
              {@const tool = item.view.slice(
                0,
                -"-import".length,
              ) as SessionTool}
              <Lazy
                load={views.loadSessionImport}
                props={{
                  tool,
                  folder: inventory.sessionImport[tool] ?? "",
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "platforms" && inventory.workspace}
              <!-- Its form is for this workspace's definitions (#518). -->
              {#key inventory.workspace.root}
                <Lazy load={views.loadPlatforms} props={{}} />
              {/key}
            {:else if item.view === "highlights"}
              {#key inventory.workspace?.root}
                <HighlightRules />
              {/key}
            {:else if item.view === "enrich" && item.subject && inventory.workspace}
              <Lazy
                load={views.loadEnrichReview}
                props={{
                  run: item.subject,
                  onclose: () => closeViewTab(item.tab, true),
                }}
              />
            {:else if item.view === "neighbours" && inventory.workspace}
              <Lazy load={views.loadNeighbours} props={{}} />
            {:else if item.view === "checks" && inventory.workspace}
              {#key inventory.workspace.root}
                <Lazy load={views.loadChecks} props={{}} />
              {/key}
            {:else if item.view === "host" && inventory.workspace}
              <HostEditor
                subject={item.subject}
                onconnect={prompt}
                onclose={() => closeViewTab(item.tab, true)}
              />
            {:else if item.view === "snippet" && inventory.workspace}
              <SnippetEditor
                tab={item.tab}
                subject={item.subject}
                onclose={() => closeViewTab(item.tab, true)}
              />
            {:else if item.view === "python-setup"}
              <Lazy
                load={views.loadPythonSetup}
                props={{ onclose: () => closeViewTab(item.tab, true) }}
              />
            {/if}
          </div>
        {/each}
        {#if joining}
          {@const question = joining}
          {@const rect =
            question.pane === null ? undefined : rects[question.pane]}
          <div
            class="pane-question"
            data-pane-dialog={question.pane}
            style:left={rect ? `${rect.left}px` : "0"}
            style:top={rect ? `${rect.top}px` : "0"}
            style:width={rect ? `${rect.width}px` : "100%"}
            style:height={rect ? `${rect.height}px` : "100%"}
          >
            <ConfirmJoin
              production={question.production}
              joining={question.count}
              onjoin={() => question.answer(true)}
              oncancel={() => question.answer(false)}
            />
          </div>
        {/if}
        {#if closingFiles}
          {@const question = closingFiles}
          {@const about = filesHost(question.tab)}
          {@const pane = placement.get(question.tab)?.pane}
          {@const rect = pane === undefined ? undefined : rects[pane]}
          <div
            class="pane-question"
            data-pane-dialog={pane}
            style:left={rect ? `${rect.left}px` : "0"}
            style:top={rect ? `${rect.top}px` : "0"}
            style:width={rect ? `${rect.width}px` : "100%"}
            style:height={rect ? `${rect.height}px` : "100%"}
          >
            <ConfirmClose
              name={(inventory.workspace &&
                findHost(inventory.workspace.tree, about)?.name) ??
                about}
              state="connected"
              environment={hostSafety(about)?.environment ?? null}
              files
              transfers={activeTransfers(about)}
              unsaved={unsavedEdit(about)}
              onclose={() => {
                // Read before clearing: `question` follows `closingFiles`.
                const tab = question.tab;
                closingFiles = null;
                closeViewTab(tab);
              }}
              oncancel={() => {
                closingFiles = null;
                requestKeys();
              }}
            />
          </div>
        {/if}
        {#if closingForm}
          {@const question = closingForm}
          {@const pane = placement.get(question.tab)?.pane}
          {@const rect = pane === undefined ? undefined : rects[pane]}
          <div
            class="pane-question"
            data-pane-dialog={pane}
            style:left={rect ? `${rect.left}px` : "0"}
            style:top={rect ? `${rect.top}px` : "0"}
            style:width={rect ? `${rect.width}px` : "100%"}
            style:height={rect ? `${rect.height}px` : "100%"}
          >
            <ConfirmClose
              name={question.form}
              state="connected"
              form
              onclose={() => {
                // Read before clearing: `question` follows `closingForm`.
                const tab = question.tab;
                closingForm = null;
                closeViewTab(tab);
              }}
              oncancel={() => {
                const field = formKeys.get(question.view);
                closingForm = null;
                // To the field that was being typed in.
                void tick().then(() => field?.isConnected && field.focus());
              }}
            />
          </div>
        {/if}
        {#if closing !== null && sessions[closing]}
          {@const tab = closing}
          {@const state = tabState(tab)}
          {@const pane = placement.get(tab)?.pane}
          {@const rect = pane === undefined ? undefined : rects[pane]}
          <div
            class="pane-question"
            data-pane-dialog={pane}
            style:left={rect ? `${rect.left}px` : "0"}
            style:top={rect ? `${rect.top}px` : "0"}
            style:width={rect ? `${rect.width}px` : "100%"}
            style:height={rect ? `${rect.height}px` : "100%"}
          >
            <ConfirmClose
              name={sessions[tab].name}
              state={state === "disconnected" ? "connected" : state}
              environment={safetyOf(sessions[tab]).environment}
              onclose={confirmClose}
              oncancel={() => {
                closing = null;
                requestKeys();
              }}
            />
          </div>
        {/if}
        {@const connectRect = rects[layout.activePane]}
        {#if activePane && activePane.active === null && connectRect}
          <div
            class="slot connect"
            data-pane={activePane.id}
            style:left="{connectRect.left}px"
            style:top="{connectRect.top}px"
            style:width="{connectRect.width}px"
            style:height="{connectRect.height}px"
          >
            {#if view.kind === "moved"}
              {@const { workspace, host, protocol, changes } = view}
              {#key `${workspace}\n${host.id}`}
                <AddressCheck
                  {changes}
                  ongo={() =>
                    void acceptLoginAddress(workspace, {
                      host: host.id,
                      changes,
                    }).then(
                      () => prompt(host, protocol, null, workspace),
                      (error) => {
                        inventory.editError = `The new address of ${host.name} could not be kept: ${error}`;
                        view = { kind: "quick" };
                      },
                    )}
                  onstop={() => (view = { kind: "quick" })}
                />
              {/key}
            {:else if view.kind === "prompt"}
              {@const { workspace, host, protocol } = view}
              {#key `${workspace}\n${host.id}`}
                <CredentialsPrompt
                  {workspace}
                  {host}
                  missingProfile={view.missingProfile}
                  withheld={view.withheld}
                  fallback={view.fallback}
                  oncancel={() => (view = { kind: "quick" })}
                  onconnect={(credentials) =>
                    connect(
                      { kind: "host", workspace, id: host.id, credentials },
                      host.name,
                      `${credentials.username}@${host.name}`,
                    )}
                  onprofile={() => prompt(host, protocol, null, workspace)}
                />
              {/key}
            {:else if !inventory.workspace}
              <Welcome
                {name}
                onswitch={switchWorkspace}
                onopen={openFolder}
                onconnect={quickConnect}
                onserial={quickSerial}
                onlocal={localShell}
              />
            {:else}
              <QuickConnect
                {name}
                jumpHosts={quickJumpHosts}
                workspace={inventory.workspace.root}
                onpalette={() => (inventory.palette = true)}
                onconnect={quickConnect}
                onserial={quickSerial}
                onlocal={localShell}
              />
            {/if}
          </div>
        {/if}
      {/if}
    </section>

    {#if leftShown}
      <div class="edge" style:left="{rail + (shownLeft ?? leftWidth)}px">
        <PanelResizer
          side="left"
          width={leftWidth}
          min={PANEL_WIDTHS.min}
          max={widest}
          onlive={(width) => (liveLeft = width)}
          oncommit={(width) =>
            void changePreferences({ leftPanelWidth: width })}
          onreset={() =>
            void changePreferences({ leftPanelWidth: PANEL_WIDTHS.left })}
          onhide={toggleSideView}
        />
      </div>
    {/if}
  </div>
  {#if commandWindow.open}
    <CommandBar
      cmd={commandWindow}
      reach={commandReach}
      onsend={sendCommand}
      onclose={closeCommandWindow}
    />
  {/if}
  <ButtonBar
    source={buttonSource}
    hidden={preferences.current.buttonBarHidden}
    onhidden={(buttonBarHidden) => void changePreferences({ buttonBarHidden })}
    onsend={async (name) => {
      await sendSnippet(name);
    }}
    onkeys={(mark) => {
      // A question about variables is the window's now.
      if (!asking) requestKeys(mark);
    }}
  />
  <StatusLine
    vault={profiles.vault}
    session={statusSession}
    {layout}
    onedit={(change) => void edit(change, undefined, false)}
    onlock={lockTheVault}
    onunlock={() => (vaultAsked = true)}
    ontftp={() => (tftpPanel = true)}
    onsftp={() => (sftpPanel = true)}
    onftp={() => (ftpPanel = true)}
  />
</div>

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

<DataNotice />
<AgentQuestionCard />

{#if savingLayout}
  <SaveLayout
    taken={savedLayouts}
    error={saveLayoutError}
    onsave={(name) => void saveLayoutAs(savingLayout ?? NO_WORKSPACE, name)}
    oncancel={() => {
      savingLayout = null;
      requestKeys();
    }}
  />
{/if}

{#if inventory.palette}
  <CommandPalette
    onconnect={prompt}
    onsnippet={(snippet) => void sendSnippetFromView(snippet)}
    target={snippetTarget}
    actions={[
      ...frontActions,
      ...paletteActions,
      ...itemActions,
      ...themePaletteActions(),
      ...shellActions,
      ...vaultActions,
      ...layoutActions,
    ]}
    onaddress={(address) => {
      quickAddress.value = address;
      void showConnectView({ kind: "quick" });
    }}
    onclose={() => (inventory.palette = false)}
  />
{/if}

<BottomNotices>
  <PolicyNotice />
  <ScriptSessionCards />
  {#if lockFailure}
    <JobNotice role="alert" data-vault-lock-failure>
      <span>{lockFailure}</span>
      <button
        type="button"
        class="compact dismiss"
        aria-label="Dismiss"
        onclick={() => (lockFailure = null)}
        ><X size={14} aria-hidden="true" /></button
      >
    </JobNotice>
  {/if}
  <LeftBehindNotice />
  {#if layoutWaits}
    <JobNotice role="status" data-layout-waits>
      <span
        >The layout opens once it is read and the changes under way, such as an
        import, are done.</span
      >
    </JobNotice>
  {/if}
  {#if inventory.editError && !(leftShown && (sideView === "hosts" || sideView === "snippets"))}
    <!-- Those two views show it themselves. -->
    <JobNotice role="alert" data-edit-error>
      <span>{inventory.editError}</span>
      <button
        type="button"
        class="compact dismiss"
        aria-label="Dismiss"
        onclick={() => (inventory.editError = null)}
        ><X size={14} aria-hidden="true" /></button
      >
    </JobNotice>
  {/if}
  {#if jobNotice}
    {@const notice = jobNotice}
    <JobNotice role="status" data-job-still-running={notice.run}>
      <span>{notice.text} Find it in Jobs.</span>
      <button
        type="button"
        class="compact"
        data-job-notice="show"
        onclick={() => {
          jobNotice = null;
          void changePreferences({ sideView: "jobs", leftPanelHidden: false });
        }}>Show in Jobs</button
      >
      <button
        type="button"
        class="compact dismiss"
        data-job-notice="dismiss"
        aria-label="Dismiss"
        onclick={() => (jobNotice = null)}
        ><X size={14} aria-hidden="true" /></button
      >
    </JobNotice>
  {/if}

  {#each hungWindows as hung (hung.window)}
    <JobNotice hung role="alert" data-not-answering={hung.window}>
      <span
        >The window of {hung.names.join(", ")} is not answering. Its sessions stay
        open: bring them here (without their earlier output), or wait for it.</span
      >
      <button
        type="button"
        class="compact"
        data-not-answering-action="take-back"
        onclick={() => void takeBack(hung.window)}>Bring them here</button
      >
      <button
        type="button"
        class="compact"
        data-not-answering-action="wait"
        onclick={() =>
          (notAnswering = notAnswering.filter(
            (each) => each.window !== hung.window,
          ))}>Wait</button
      >
    </JobNotice>
  {/each}
  {#if takeBackError}
    <JobNotice role="alert" data-take-back-error>
      <span>The sessions could not be brought here: {takeBackError}</span>
      <button
        type="button"
        class="compact dismiss"
        aria-label="Dismiss"
        onclick={() => (takeBackError = null)}
        ><X size={14} aria-hidden="true" /></button
      >
    </JobNotice>
  {/if}
  <SecretLookupsNotice />
  <UpdateNotice live={liveSessions} />
  <AgentRequestNotice />
  <FolderApprovalNotice
    root={inventory.workspace?.root ?? null}
    revision={inventory.workspace?.revision ?? null}
    onapproved={() => void refreshProfiles()}
  />
  <LoginsWaitingNotice
    root={inventory.workspace?.root ?? null}
    revision={inventory.workspace?.revision ?? null}
  />
  <VaultNotice
    onlocked={() => {
      reopenAfterUnlock = false;
      vaultLocked = true;
    }}
  />
  {#if layout}
    <RestoreBar
      offer={noTabsOpen ? layoutOffered : null}
      closed={closedTabs.length}
      reconnectable={reconnectableTabs.length}
      onrestore={() => void restoreKept({ kind: "last" })}
      ondismiss={dismissOffer}
      onconnectall={() => void connectClosed(closedTabs, null)}
    />
  {/if}
</BottomNotices>

{#if switcher}
  <WorkspacesDialog
    onswitch={switchWorkspace}
    onopen={openFolder}
    onclose={() => {
      switcher = false;
      requestKeys();
    }}
  />
{/if}

<ConfirmCloseJumps ondone={() => requestKeys()} />

{#if tftpPanel}
  <TftpPanel
    onclose={() => {
      tftpPanel = false;
      requestKeys();
    }}
  />
{/if}

{#if sftpPanel}
  <SftpPanel
    onclose={() => {
      sftpPanel = false;
      requestKeys();
    }}
  />
{/if}

{#if ftpPanel}
  <FtpPanel
    onclose={() => {
      ftpPanel = false;
      requestKeys();
    }}
  />
{/if}

{#if unsavedQuestion.current}
  {@const asked = unsavedQuestion.current}
  <ConfirmUnsaved
    hosts={asked.hosts}
    snippets={asked.snippets}
    doing={asked.doing}
    error={asked.error}
    onsave={() => asked.answer("save")}
    ondiscard={() => asked.answer("discard")}
    oncancel={() => asked.answer("cancel")}
  />
{/if}

{#if quitting}
  <ConfirmQuit
    product={name}
    {...quitting}
    onquit={() => void closeMainWindow()}
    oncancel={() => (quitting = null)}
  />
{/if}

{#if switching}
  {@const { from, live, elsewhere, transfers, edits, forms, decide } =
    switching}
  <ConfirmSwitch
    {from}
    {live}
    {elsewhere}
    {transfers}
    {edits}
    {forms}
    onkeep={() => decide("keep")}
    onclosesessions={() => decide("close")}
    oncancel={() => decide("cancel")}
  />
{/if}

{#if replacing}
  {@const { layout, transfers, edits, forms, decide } = replacing}
  <ConfirmOpenLayout
    {layout}
    {transfers}
    {edits}
    {forms}
    onopen={() => decide(true)}
    oncancel={() => decide(false)}
  />
{/if}

{#if adopting}
  {@const { path, decide } = adopting}
  <ConfirmOpenFolder
    {path}
    onopen={() => decide(true)}
    oncancel={() => decide(false)}
  />
{/if}

{#if vaultLocked}
  <UnlockVault
    {name}
    onunlocked={() => {
      vaultLocked = false;
      if (reopenAfterUnlock) reopenWorkspace();
    }}
    onstartedover={() => {
      vaultLocked = false;
      reopenWorkspace();
    }}
  />
{/if}

{#if vaultAsked && !vaultLocked}
  <VaultUnlockCard
    window
    reason="Stored logins wait for the master password. Open sessions stayed connected."
    onunlocked={() => {
      vaultAsked = false;
      requestKeys();
      void refreshProfiles();
    }}
    oncancel={() => {
      vaultAsked = false;
      requestKeys();
    }}
  />
{/if}

{#if inventory.dialog}
  {#key inventory.dialog}
    <Dialog
      request={inventory.dialog}
      onclose={() => (inventory.dialog = null)}
      onfailedlater={(error) => (inventory.editError = error)}
    />
  {/key}
{/if}

{#if lostComments.current}
  {@const { lost, answer } = lostComments.current}
  <ConfirmLostComments
    {lost}
    onremove={() => answer(true)}
    oncancel={() => answer(false)}
  />
{/if}

<style>
  .window {
    height: 100%;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto auto;
  }

  .layout {
    position: relative;
    min-height: 0;
    display: grid;
  }

  /* Holds a panel's resize handle, on the panel's inner edge. */
  .edge {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 0;
  }

  .side-view {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-right: 1px solid var(--border);
  }

  .side-view > :global(*) {
    flex: 1 1 auto;
    min-height: 0;
  }

  .hosts-area {
    display: flex;
    flex-direction: column;
  }

  .hosts-area > :global(*) {
    flex: 1 1 auto;
    min-height: 0;
  }

  /* With the details sheet open, the tree keeps the top of the side view
     (so that selecting in it changes what the sheet shows). */
  .side-view > .hosts-area.under-sheet {
    flex: 0 0 38%;
    min-height: 10rem;
  }

  /* The problems line would sit wedged between the short tree and the
     sheet; the rail's Hosts icon marks the problems meanwhile. */
  .hosts-area.under-sheet :global(footer.problems) {
    display: none;
  }

  .centre {
    position: relative;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    display: flex;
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

  /* A question about one pane's tab, over that pane's body only (#74):
     the other panes stay usable. */
  .pane-question {
    position: absolute;
    z-index: 5;
    min-width: 0;
    min-height: 0;
  }

  .slot.connect {
    background: var(--bg);
  }
</style>
