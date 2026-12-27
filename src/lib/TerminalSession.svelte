<script module lang="ts">
  import { fileStem } from "./closedTabs";
  import { stopPasteInCore } from "./paste";

  /**
   * The parts of a paste in this window (each member's of a group paste,
   * each session's of a paste to the sessions shown) share its stop, named
   * by the plan's token: Stop, or a key typed in any member's terminal,
   * stops every part. A part that has not begun yet finds the token
   * stopped and sends nothing.
   */
  const pasteStops = new Map<string, Set<() => void>>();
  const pastesStopped = new Set<string>();
  /** The parts of a paste to several sessions queued here and not over. */
  const partsQueued = new Map<string, number>();
  /** Forgets the paste `token` here once no part of it is left. */
  function forgetPasteHere(token: string) {
    if (!pasteStops.has(token) && !partsQueued.has(token))
      pastesStopped.delete(token);
  }
  /** A part of the paste `token` is queued here (#353). */
  function partQueued(token: string) {
    partsQueued.set(token, (partsQueued.get(token) ?? 0) + 1);
  }
  /** A part of the paste `token` is over. */
  function partDone(token: string) {
    const left = (partsQueued.get(token) ?? 1) - 1;
    if (left > 0) partsQueued.set(token, left);
    else partsQueued.delete(token);
    forgetPasteHere(token);
  }
  /** Ends the parts of the paste `token` that this window is sending. */
  function stopPasteHere(token: string) {
    pastesStopped.add(token);
    for (const stop of [...(pasteStops.get(token) ?? [])]) stop();
  }
  /**
   * Stops the paste `token` (#353): in the core, which sends none of its
   * lines not yet sent to any session and tells every window, and here at
   * once. `typedIn`: the session in whose terminal a key did it, which
   * stops every other paste a key there does (#536).
   */
  function stopPasteEverywhere(token: string, typedIn?: number) {
    stopPasteHere(token);
    void stopPasteInCore(token, typedIn).catch(() => {});
  }

  /** A paste of a tab's own being planned or sent, as Ctrl+C typed while
   * keys wait for it cancels it (#376): its lines not sent yet are not. */
  interface PasteCancel {
    cancelled: boolean;
    /** The plan's token, once it has one. */
    token?: string;
  }
  /** A paste typed keys wait for (#376). */
  interface Hold {
    done: boolean;
    /** Sent whole. */
    sent: boolean;
    /** Ctrl+C can cancel it (a group paste's hold cannot). */
    cancellable: boolean;
    cancel(): void;
  }
  /** Keys held longer than this are said on the terminal (#376). */
  const HELD_NOTE_MS = 1000;
  /** How long a group paste's keys wait for the tab's own part to arrive
   * once the paste was handed to the members; then they are dropped. */
  const OWN_PART_WAIT_MS = 10_000;
  /** How long a part's outcome is kept for a wait that comes later. */
  const OWN_PART_KEPT_MS = 120_000;
</script>

<script lang="ts">
  import { NO_WORKSPACE, type WorkspaceRoot } from "./madeFor";
  import {
    askToCloseJumps,
    followSessionJumps,
    forgetSessionJumps,
    jumpsOfSession,
    jumpText,
  } from "./jumps.svelte";
  import { FitAddon } from "@xterm/addon-fit";
  import { SearchAddon, type ISearchOptions } from "@xterm/addon-search";
  import { SerializeAddon } from "@xterm/addon-serialize";
  import { Terminal } from "@xterm/xterm";
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { webglRenderer } from "./renderer";
  import { BellScanner } from "./bell";
  import { gitOutcomeText, shrunkText } from "./jobs";
  import ForwardsMarker from "./ForwardsMarker.svelte";
  import MultiSendWaiting from "./MultiSendWaiting.svelte";
  import { isRawKey } from "./keyBindings";
  import type { HandedOn } from "./groupPaste";
  import {
    isTyping,
    terminalInput,
    type Input,
    type TerminalInput,
  } from "./terminalInput";
  import { unserializedModes } from "./handover";
  import { cardOver, giveKeys, questionHasKeys } from "./keys";
  import { anyOver } from "./overWindow";
  import { typedLetter } from "./keyBindings";
  import { applicationKeypadKey } from "./keypad";
  import { scrollbackText } from "./scrollbackText";
  import { saveScrollbackText } from "./scrollback";
  import { HexCapture } from "./hexdump";
  import HexView from "./HexView.svelte";
  import { highlighting, highlightTerminal } from "./highlight.svelte";
  import AgentForwardingCheck from "./AgentForwardingCheck.svelte";
  import X11ForwardingCheck from "./X11ForwardingCheck.svelte";
  import X11Marker from "./X11Marker.svelte";
  import RemoteForwardCheck from "./RemoteForwardCheck.svelte";
  import LoginBackupCheck from "./LoginBackupCheck.svelte";
  import HostKeyCheck from "./HostKeyCheck.svelte";
  import LogTicketQuestion from "./LogTicketQuestion.svelte";
  import AddressCheck from "./AddressCheck.svelte";
  import VaultUnlockCard from "./VaultUnlockCard.svelte";
  import {
    acceptLoginAddress,
    type AddressChange,
    type AddressChanges,
  } from "./credentials";
  import LoginQuestions from "./LoginQuestions.svelte";
  import RoleIcon from "./RoleIcon.svelte";
  import SessionMenu, {
    type SessionAction,
    type SessionMove,
  } from "./SessionMenu.svelte";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import Search from "@lucide/svelte/icons/search";
  import { onFontPart } from "./fonts";
  import { TRANSPORT_NAMES } from "./ways";
  import NegotiationFailure from "./NegotiationFailure.svelte";
  import PasteConfirm from "./PasteConfirm.svelte";
  import StepsConfirm from "./StepsConfirm.svelte";
  import ModemTransfer from "./ModemTransfer.svelte";
  import TransferQuestionCard from "./TransferQuestionCard.svelte";
  import {
    answerTransfer,
    cancelTransfer,
    followTransfers,
    followZmodemOffers,
    protocolName,
    protocolsFor,
    usualProtocol,
    refuseZmodem,
    startTransfer,
    transferEnded,
    baseName,
    type ModemProtocol,
    type TransferAction,
    type TransferStatus,
  } from "./modem";
  import { sizeText } from "./files";
  import BreakCheck from "./BreakCheck.svelte";
  import {
    recordDiscard,
    recordStart,
    recordStop,
    startSteps,
    stepsPreview,
    stopSteps,
  } from "./steps";
  import {
    ENVIRONMENT_NAMES,
    approvePaste,
    controlLinesOf,
    forgetPaste,
    onInputRefused,
    onPasteStopped,
    pastePartOver,
    pasteWaitBegin,
    pasteWaitEnd,
    pasteWaitLine,
    planPaste,
    type ShownControlLine,
    type GuardedLine,
    type PastePlan,
  } from "./paste";
  import {
    fontStack,
    isDark,
    palette,
    preferences,
    preferencesSaved,
    terminalTheme,
    zoomFont,
    type Preferences,
  } from "./preferences.svelte";
  import { followOutput, showNewest } from "./followOutput";
  import { readable } from "./palettes";
  import {
    discardSession,
    openSession,
    newPasteId,
    reconnectFailure,
    followLoginAnswers,
    restartAutoReconnect,
    stopAutoReconnect,
    type AgentForwardingDecision,
    type AgentForwardingQuestion,
    type X11Decision,
    type X11Question,
    type BreakApproval,
    type BreakQuestion,
    type RemoteForwardDecision,
    type RemoteForwardQuestion,
    logTicketNeeded,
    type HostKeyDecision,
    type HostKeyQuestion,
    type KeyRun,
    type LineAnswer,
    type LoginAnswered,
    type LoginPrompt,
    type LoginBackupOutcome,
    type NegotiatedAlgorithms,
    type Session,
    type SessionSource,
    type SessionState,
  } from "./session";
  import { testHandles } from "./smokeRun";
  import { groupView } from "./groupState.svelte";
  import type { TabId } from "./layout";
  import type { Environment, PasteSafety, Role } from "./workspace";
  import type { Recorded } from "./recordedSnippets";

  interface Props {
    source: SessionSource;
    /** The layout's tab this session is shown in. */
    tab: TabId;
    /**
     * The multi-send group's size if this session's tab is in it, else
     * null: what is typed here then reaches every connected member.
     */
    groupSize: number | null;
    /**
     * Adds this session's tab to the multi-send group, or takes it out;
     * without it multi-send is not offered.
     */
    ontogglegroup?: () => void;
    /** Ends the multi-send group. */
    onendgroup?: () => void;
    /**
     * Takes a paste (or snippet text) made here while the tab is in the
     * multi-send group: the group's paste is planned and confirmed once for
     * every member, then sent to each with `pasteLines` (#36). `key`: the
     * chord of the mapped key that pastes it (#374). Resolves to the
     * plan's token once it was handed to the members (null: it was not),
     * and whether this tab is one: typed keys wait for its part (#376).
     */
    ongrouppaste: (
      text: string,
      key?: string,
    ) => Promise<HandedOn | null> | void;
    /** Shown in the header, such as `user@host:port`. */
    title: string;
    /** The host's address, if the title does not show it; null: none. */
    address: string | null;
    /** The jump host the session goes through; null: none. */
    jumpHost: string | null;
    /** The workspace its host is in, by its root; null: not a host of one. */
    workspace: WorkspaceRoot | null;
    /** Told the terminal's columns and rows whenever they change. */
    onsize?: (size: { cols: number; rows: number }) => void;
    /** The role of the session's host, if it has one. */
    role: Role | null;
    /** Its host's environment (the border colour) and paste line delay. */
    safety: PasteSafety;
    /** The session's name, as its tab shows it (for the paste question). */
    name: string;
    /** Whether this session is on screen (the tab its pane shows). */
    shown: boolean;
    /** Whether the keyboard goes to it (the session of the active pane). */
    focused: boolean;
    /** Raised to give the focused terminal the keys again (a tab clicked). */
    focusRequest?: number;
    /** Told every state the session goes through. */
    onstate?: (state: SessionState) => void;
    /** Told when the terminal rings its bell, and when output arrives:
     * what the tab marks while it is not shown (#106). */
    onbell?: () => void;
    onactivity?: () => void;
    /** Called when the user leaves this session's view. */
    ondismiss: () => void;
    /** Called with this session's id when the user duplicates it. */
    /** Called with this session's id when the user duplicates it; without
     * it (a session window), Duplicate is not offered. */
    onduplicate?: (id: number) => void;
    /**
     * Called when the user asks to log in with a password after the SSH
     * agent did not work; without it, that is not offered.
     */
    onpasswordlogin?: (reason: string) => void;
    /**
     * Opens the session's host through the system's ssh client, when the
     * app's own SSH cannot negotiate with it (#27); without it, the
     * negotiation message does not offer that.
     */
    onsystemssh?: () => void;
    /**
     * Opens the details sheet on the session's host; without it (quick
     * connect, or a host no longer in the open workspace) there is none.
     */
    ondetails?: () => void;
    /** Opens "Save as host" for a quick session (#132); without it the
     * action is not offered. */
    onsaveashost?: () => void;
    /**
     * Opens the host's Files tab (#103), in the main window; offered for
     * SSH sessions only. Without it (quick connect, a host not in the open
     * workspace) there is none.
     */
    onfiles?: () => void;
    /** Shows the snippets, to send one to this session. */
    onsnippets?: () => void;
    /**
     * Moving the session to another window (#84, #85): into a new window
     * or an open session window, or back to the main window. Offered in
     * the session's menu, each disabled while `moveRefusal` (or its own
     * `refusal`) gives a reason.
     */
    moves?: SessionMove[];
    /**
     * Why the window holds a question about this session (snippet
     * variables, a group paste), which a move would lose; null: none.
     */
    windowQuestion?: string | null;
    /**
     * The window's "send the next key as it is" is armed for this tab
     * (#101): says so on the terminal. The key itself is marked raw by the
     * window (`markRawKey`), which this terminal then leaves to xterm.js.
     */
    nextKeyArmed?: boolean;
    /**
     * Shows the steps a recording of this session made (#162), as a new
     * unsaved snippet. Without it "Record…" is not offered.
     */
    onrecorded?: (recorded: Recorded) => void;
  }

  let {
    source,
    tab,
    groupSize,
    ontogglegroup,
    onendgroup,
    ongrouppaste,
    title,
    address,
    jumpHost,
    workspace,
    onsize,
    role,
    safety,
    name,
    shown,
    focused,
    focusRequest = 0,
    onstate,
    onbell,
    onactivity,
    ondismiss,
    onduplicate,
    onpasswordlogin,
    onsystemssh,
    ondetails,
    onsaveashost,
    onfiles,
    onsnippets,
    moves = [],
    windowQuestion = null,
    nextKeyArmed = false,
    onrecorded,
  }: Props = $props();

  /** Written first in a terminal whose earlier output is lost (#84). */
  const LOST_LINE =
    "\x1b[2m--- earlier output was lost: the window showing it closed ---\x1b[0m\r\n";

  /** Set once the session has gone to another window: not discarded. */
  let moved = false;
  /** Pastes queued or still being sent, line by line. */
  let pastes = $state(0);
  /** The session is giving itself up and waits for its input to be sent
   * (#220): a second press of the move key is told so, not obeyed. */
  let movePending = $state(false);
  /** Why a move that waited ended without moving (shown until dismissed). */
  let moveEnded = $state<string | null>(null);
  /** How long a move waits for the queued input to be answered. */
  const MOVE_WAIT_MS = 10_000;
  /** Set while a move waits: ends it when the session closes. */
  let onMoveClosed: (() => void) | null = null;

  /**
   * Why the session cannot move to another window now, or null (#84):
   * what lives in this window would be lost or cut in half by a move.
   */
  export function moveRefusal(): string | null {
    if (!session) return "Not until the session has opened";
    if (status.state === "connecting")
      return "Not while the session is connecting";
    if (
      prompt ||
      hostKey ||
      agentQuestion ||
      x11Question ||
      remoteQuestion ||
      addressQuestion ||
      pasteQuestion ||
      stepsQuestion ||
      breakQuestion ||
      ticketQuestion
    )
      return "Not while a question about the session is open";
    // Its events come to this window only.
    if (stepsRun) return "Not while a snippet's steps run on it";
    if (recording) return "Not while it is being recorded";
    if (transferRunning) return "Not while a file transfer runs on it";
    if (windowQuestion) return windowQuestion;
    if (movePending) return "Already moving once its input is sent";
    if (pastes > 0) return "Not while a paste is still being sent";
    return null;
  }

  /** Gives the session up for another window (set up on mount). */
  let giveUp: () => Promise<{
    id: number;
    snapshot: string;
  } | null> = async () => null;

  /**
   * Gives the session up to move it to another window (#84): once every
   * byte this window was given is in the terminal, returns the session's
   * id and the terminal's screen and scrollback, with its modes, as
   * escape sequences. Null if it cannot move now (`moveRefusal`). From
   * then on the terminal shows nothing more, and going away leaves the
   * session open; `takeBack` undoes it if the move fails.
   */
  export function handOver() {
    return giveUp();
  }

  /** Shows the session here again after a failed move. */
  export async function takeBack() {
    if (!session) return;
    moved = false;
    await session.reattach();
  }

  let container: HTMLDivElement;
  /** For focusing the terminal again after a login prompt. */
  let xterm: Terminal | null = null;
  let session = $state<Session | null>(null);
  /**
   * Input made before the session's open was answered, sent in order once
   * it is. Output can arrive before that answer, and the terminal's reply
   * to it must not be lost: a local shell's ConPTY asks for the cursor
   * position first and holds the shell until it has the answer.
   */
  let unsent: (() => void)[] = [];
  /** How many production devices the multi-send group holds (#117): the
   * frame of the terminal being typed in says so. */
  const groupProduction = $derived(
    groupSize === null ? 0 : (groupView.overview?.production ?? 0),
  );
  let status = $state<SessionState>({ state: "connecting" });
  /** The server's login questions waiting for answers, with a new key each. */
  let prompt = $state<{ prompt: LoginPrompt; key: number } | null>(null);
  let prompts = 0;
  /** The host key waiting for a decision, with a new key each. */
  let hostKey = $state<{ question: HostKeyQuestion; key: number } | null>(null);
  /** A reconnect by hand whose stored password would go to a new address
   * (#93): asked before anything is sent. */
  let addressQuestion = $state<AddressChanges | null>(null);
  /** A reconnect whose stored login waits for the vault to be unlocked
   * (#96): why, while the master password is asked. */
  let vaultQuestion = $state<string | null>(null);
  /** Whether to forward the SSH agent, waiting for an answer, with a new
   * key each. */
  /** The question for the log file name's ticket (#151), asked before the
   * session opens: `answer` gets the ticket, `null` to go on without one
   * (and `undefined` when the pane is closed meanwhile). */
  let ticketQuestion = $state<{
    answer: (ticket: string | null | undefined) => void;
  } | null>(null);
  let agentQuestion = $state<{
    question: AgentForwardingQuestion;
    key: number;
  } | null>(null);
  let x11Question = $state<{
    question: X11Question;
    key: number;
  } | null>(null);
  let remoteQuestion = $state<{
    question: RemoteForwardQuestion;
    key: number;
  } | null>(null);
  /** What each connection agreed on, jump hosts first. */
  let algorithms = $state<NegotiatedAlgorithms[]>([]);
  /** Whether this connection showed output before it connected: an SSH
   * login banner (#134), which the login questions leave readable. */
  let bannerShown = $state(false);
  /** Why the session's log could not be written; null: logging works. */
  let logFailure = $state<string | null>(null);
  /** The device's login questions this connection answered from the
   * credential profile (#131). */
  let loginAnswered = $state<LoginAnswered | null>(null);
  /** How this connection's backup on login ended; null: none (yet). */
  let backup = $state<LoginBackupOutcome | null>(null);
  /** Why the backup on login could not be written to the git store (#163);
   * null: it was, or none is named. */
  let gitStoreFailed = $state<string | null>(null);
  /** Whether the failed backup's notice was dismissed. */
  let backupNoticeDismissed = $state(false);
  /** Why the user's "always" could not be kept on this computer (#89);
   * null: it was, or no answer was given. */
  let backupNotKept = $state<string | null>(null);
  /** A paste waiting for the user to confirm it; see `pasteText`. */
  let pasteQuestion = $state<{
    text: string;
    lineCount: number;
    environment: Environment | null;
    lineDelayMs: number;
    controls: boolean;
    controlLines: ShownControlLine[];
    controlLineCount: number;
    markerRemoved: boolean;
    guarded: GuardedLine[];
    answer: (send: boolean) => void;
  } | null>(null);

  function answerPaste(send: boolean) {
    pasteQuestion?.answer(send);
    pasteQuestion = null;
    xterm?.focus();
  }

  /** A snippet's steps waiting for the user's yes (#23). */
  let stepsQuestion = $state<{
    snippet: string;
    preview: string[];
    count: number;
    environment: Environment | null;
    guarded: GuardedLine[];
    answer: (run: boolean) => void;
  } | null>(null);
  /** The snippet's steps running on the session: which, and where. */
  let stepsRun = $state<{
    snippet: string;
    index: number;
    count: number;
    doing: string;
    /** The question last answered, if any. */
    answered: string | null;
    /** The value last kept (#162), as `{{name}} = value`, if any. */
    kept: string | null;
  } | null>(null);
  /** How the steps last run here ended, until dismissed. */
  let stepsEnded = $state<{
    snippet: string;
    kind: string;
    message: string;
  } | null>(null);

  /** A paste of several lines being sent (#115): which, how far, and
   * whether it waits for the device's prompt before the next line. */
  let pasteRun = $state<{
    name: string;
    lines: number;
    sent: number;
    waiting: boolean;
  } | null>(null);
  const pasteProgress = $derived(
    pasteRun ? `${pasteRun.sent} of ${pasteRun.lines} lines sent` : "",
  );
  /** Why the last paste ended before its last line, until dismissed. */
  let pasteEnded = $state<{ kind: string; message: string } | null>(null);
  /** Stops the paste being sent now (set while one is): every part of it,
   * in the core too (#353). `typedIn`: the session a key was typed in. */
  let stopPasteNow: (typedIn?: number) => void = () => {};
  /** Stops this session's part of the paste being sent now: the whole
   * paste unless it is a part of one to several sessions. */
  let stopOwnPaste: () => void = () => {};
  /** Set from a close by the user until the session opens again: a paste
   * sends no more lines (#353). */
  let closing = false;
  /** The user closed it since its last reconnect was asked for. Unlike
   * `closing`, which the new connection's first state clears. */
  let closeAsked = false;

  /** The Stop button of a paste in flight. */
  function stopPaste() {
    stopPasteNow();
    xterm?.focus();
  }

  function answerSteps(run: boolean) {
    stepsQuestion?.answer(run);
    stepsQuestion = null;
    xterm?.focus();
  }

  /**
   * Runs the steps of the snippet `snippet` on this session (#23), its
   * variables given by `answers` (the window asked for those its host
   * lacks): shown first and confirmed where the paste rule says (always on
   * production), then run by the core, which waits for the device between
   * lines. Shown in a bar with Stop while it runs; typing in the terminal
   * stops it too. Returns why it could not start, or null. `workspace`: the
   * one whose snippet it is, by its root (#518).
   */
  export async function runSteps(
    workspace: WorkspaceRoot,
    snippet: string,
    answers: Record<string, string>,
  ): Promise<string | null> {
    const id = session?.id;
    if (id === undefined || status.state !== "connected")
      return "the session is no longer connected";
    if (stepsRun) return "steps already run on this session; stop them first";
    let preview;
    try {
      preview = await stepsPreview(workspace, id, snippet, answers);
    } catch (reason) {
      return String(reason);
    }
    if (preview.kind === "missing")
      return `it has no value for ${preview.names.join(", ")}`;
    // Each would go out as `?`, the help key; the core refuses them too.
    if (preview.unencodableShown !== "")
      return `the host's encoding cannot hold ${preview.unencodableShown}; each would be sent as ? (the help key).`;
    const { count, environment } = preview;
    if (preview.confirm) {
      const lines = preview.preview;
      const run = await new Promise<boolean>((answer) => {
        stepsQuestion = {
          snippet,
          preview: lines,
          count,
          environment,
          guarded: preview.guarded.map((hit) => ({ ...hit, sessions: [] })),
          answer,
        };
      });
      if (!run) return null;
      // Before Stop is offered: until the steps start, it would stop nothing.
      await preferencesSaved();
      if (status.state !== "connected")
        return "the session is no longer connected";
    }
    stepsEnded = null;
    stepsRun = {
      snippet,
      index: 0,
      count,
      doing: "Starting",
      answered: null,
      kept: null,
    };
    try {
      await startSteps(
        workspace,
        id,
        snippet,
        answers,
        preview.digest,
        preview.confirm,
        (event) => {
          if (event.kind === "ended") {
            stepsRun = null;
            stepsEnded = {
              snippet,
              kind: event.end.kind,
              message: event.message,
            };
          } else if (event.kind === "step" && stepsRun) {
            stepsRun = {
              ...stepsRun,
              index: event.index,
              count: event.count,
              doing: event.doing,
            };
          } else if (event.kind === "skipped" && stepsRun) {
            stepsRun = {
              ...stepsRun,
              index: event.index,
              count: event.count,
              doing: `skipped (${event.doing})`,
            };
          } else if (event.kind === "answered" && stepsRun) {
            stepsRun = { ...stepsRun, answered: event.question };
          } else if (event.kind === "kept" && stepsRun) {
            stepsRun = {
              ...stepsRun,
              kept: `{{${event.name}}} = ${event.value}`,
            };
          }
        },
      );
    } catch (reason) {
      stepsRun = null;
      return String(reason);
    }
    // A dialog opened meanwhile keeps the keyboard.
    if (!anyOver()) xterm?.focus();
    return null;
  }

  /** The XMODEM or YMODEM form asked for from the menu (#47), if open. */
  let transferAsk = $state<"send" | "receive" | null>(null);
  /** The protocol the form starts with: ZMODEM when the device offered it
   * (#135), else the usual one of the session's kind. */
  let transferProtocol = $state<ModemProtocol>("xmodem1k");
  /** A device's `sz` (receive) or `rz` (send) that announced itself and
   * waits for the user's answer (#135). */
  let zmodemOffer = $state<"send" | "receive" | null>(null);
  const transferProtocols = $derived(protocolsFor(session?.transport ?? ""));

  function askTransfer(
    direction: "send" | "receive",
    protocol?: ModemProtocol,
  ) {
    transferProtocol = protocol ?? usualProtocol(session?.transport ?? "");
    transferAsk = direction;
  }

  /** Takes up the device's offer: the form, set for ZMODEM. */
  function acceptZmodem() {
    if (zmodemOffer === null) return;
    askTransfer(zmodemOffer, "zmodem");
    zmodemOffer = null;
  }

  /** Turns the offer down: the device's program is told to stop. */
  function refuseOffer() {
    const id = session?.id;
    zmodemOffer = null;
    if (id !== undefined) void refuseZmodem(id).catch(() => {});
    xterm?.focus();
  }
  /** The transfer running on the session, or the last one, until
   * dismissed. */
  let transfer = $state<TransferStatus | null>(null);
  const transferRunning = $derived(
    transfer !== null && !transferEnded(transfer),
  );

  // Its progress, and its login answered from the credential profile
  // (#131), come to every window: this one keeps this session's.
  $effect(() => {
    const id = session?.id;
    if (id === undefined) return;
    let gone = false;
    let unlisten: (() => void) | null = null;
    let answersUnlisten: (() => void) | null = null;
    void followLoginAnswers(id, (answered) => (loginAnswered = answered)).then(
      (stop) => {
        if (gone) stop();
        else answersUnlisten = stop;
      },
    );
    void followTransfers(id, (status) => (transfer = status)).then((stop) => {
      if (gone) stop();
      else unlisten = stop;
    });
    let offersUnlisten: (() => void) | null = null;
    void followZmodemOffers(id, (direction) => {
      // Closed by itself (the program is over): the bar goes.
      if (direction === null) zmodemOffer = null;
      // Not while a transfer or its form is up: the device repeats itself.
      else if (transferAsk === null && !transferRunning)
        zmodemOffer = direction;
    }).then((stop) => {
      if (gone) stop();
      else offersUnlisten = stop;
    });
    return () => {
      gone = true;
      unlisten?.();
      answersUnlisten?.();
      offersUnlisten?.();
    };
  });

  async function beginTransfer(
    protocol: ModemProtocol,
    action: TransferAction,
    resume: boolean,
  ): Promise<string | null> {
    const id = session?.id;
    if (id === undefined || status.state !== "connected")
      return "The session is no longer connected.";
    try {
      await startTransfer(id, protocol, action, resume);
      zmodemOffer = null;
    } catch (reason) {
      return String(reason);
    }
    transferAsk = null;
    if (!anyOver()) xterm?.focus();
    return null;
  }

  function stopTransfer() {
    const id = session?.id;
    if (id !== undefined) void cancelTransfer(id).catch(() => {});
    xterm?.focus();
  }

  /** The user's answer to the question `question` the ZMODEM receive
   * asks (#351): the core drops one naming another question. */
  function answerQuestion(question: number, yes: boolean) {
    const id = session?.id;
    if (id !== undefined)
      void answerTransfer(id, question, yes).catch(() => {});
    xterm?.focus();
  }

  /** What the progress bar says of the transfer. */
  function transferText(status: TransferStatus): string {
    const verb = status.direction === "send" ? "Sending" : "Receiving";
    const how = protocolName(status.protocol);
    const file = status.file ?? (status.filesDone > 0 ? "the next file" : "");
    switch (status.state.kind) {
      case "waiting":
        return status.direction === "send"
          ? `${how}: waiting for the device to ask for ${file || "the file"}`
          : `${how}: waiting for the device to start sending`;
      case "running": {
        const of =
          status.fileSize === null ? "" : ` of ${sizeText(status.fileSize)}`;
        // Receiving: the count the device announced, if it did (#351).
        const total = status.filesTotal ?? status.announced?.files ?? null;
        const done = status.filesDone + (status.filesSkipped ?? 0);
        const count =
          total !== null && total > 1
            ? ` (file ${Math.min(done + 1, total)} of ${total})`
            : "";
        return `${verb} ${file}${count} with ${how}: ${sizeText(status.fileBytes)}${of}`;
      }
      case "done": {
        const files =
          status.filesDone === 1 ? "1 file" : `${status.filesDone} files`;
        // The folder once, then each file's name.
        const first = status.saved[0];
        const folder = first?.slice(0, first.length - baseName(first).length);
        const where = first
          ? `: ${status.saved.map(baseName).join(", ")} in ${folder}`
          : "";
        return `${how} ${status.direction === "send" ? "sent" : "received"} ${files} (${sizeText(status.bytes)})${where}${skippedText(status)}`;
      }
      case "cancelled":
        return status.state.byDevice
          ? `${how}: the device cancelled the transfer${receivedText(status)}${skippedText(status)}${keptText(status)}`
          : `${how}: transfer cancelled${receivedText(status)}${skippedText(status)}${keptText(status)}`;
      case "failed":
        return `${how}: ${status.state.reason}${skippedText(status)}${keptText(status)}`;
    }
  }

  /** The files received before a transfer stopped, if any. */
  function receivedText(status: TransferStatus): string {
    const saved = status.saved ?? [];
    return saved.length === 0
      ? ""
      : `; received ${saved.map(baseName).join(", ")}`;
  }

  /** The files a ZMODEM transfer refused or the device skipped: how many
   * (#351), and the first ones with why. */
  function skippedText(status: TransferStatus): string {
    const skipped = status.skipped ?? [];
    const count = Math.max(status.filesSkipped ?? 0, skipped.length);
    if (count === 0) return "";
    const more =
      count > skipped.length ? `; and ${count - skipped.length} more` : "";
    return `; skipped ${count === 1 ? "1 file" : `${count} files`}: ${skipped.join("; ")}${more}`;
  }

  /** The part files a ZMODEM receive kept to go on with. */
  function keptText(status: TransferStatus): string {
    const kept = status.kept ?? [];
    return kept.length === 0
      ? ""
      : `; kept ${kept.map(baseName).join(", ")} to resume`;
  }

  /** How far the current file is, from 0 to 1; null: not known. */
  const transferShare = $derived(
    transfer && transfer.fileSize
      ? Math.min(1, transfer.fileBytes / transfer.fileSize)
      : null,
  );

  function stopRun() {
    const id = session?.id;
    if (id !== undefined) void stopSteps(id).catch(() => {});
    xterm?.focus();
  }

  /** The connections that use outdated algorithms (legacy crypto), an RSA
   * login key's SHA-1 signature included (#497). */
  const legacy = $derived(
    algorithms.filter((a) => a.legacy.length > 0 || a.sha1Login),
  );
  const legacyTitle = $derived(
    legacy
      .map((a) => {
        const names = a.sha1Login
          ? [...a.legacy, "ssh-rsa (login key's signature)"]
          : a.legacy;
        const then =
          a.sha1Login === "needsLegacyCrypto"
            ? "\nA coming release will refuse this login unless Legacy crypto is on for it"
            : a.sha1Login === "notAllowed"
              ? "\nA coming release will refuse this login: your organisation does not allow outdated algorithms"
              : "";
        return `${a.jumpHost ? `Jump host ${a.jumpHost}` : "This device"}: ${names.join(", ")}${then}`;
      })
      .join("\n"),
  );

  function decideHostKey(decision: HostKeyDecision) {
    if (hostKey) session?.decideHostKey(hostKey.question.id, decision);
    hostKey = null;
    xterm?.focus();
  }

  /** The header marker's title for where the backup on login stands. */
  function backupTitle(outcome: LoginBackupOutcome): string {
    switch (outcome.kind) {
      case "asking":
        return "The workspace asks to back up this host at login: nothing is sent until you answer";
      case "declined":
        return "Not backed up at this login: you said not now";
      case "notKept":
        return `Backing up on login this once: ${outcome.reason}`;
      case "started":
        return "Backing up on login, on a second channel you do not see";
      case "saved":
        return `Backed up on login: the configuration was saved as ${outcome.version}${outcome.shrunk ? `, ${shrunkText(outcome.shrunk)}` : ""}`;
      case "unchanged":
        return `Backed up on login: the configuration is unchanged since ${outcome.version}`;
      case "failed":
        return `The backup on login failed: ${outcome.reason}`;
      case "gitStore":
        return gitOutcomeText(outcome.outcome);
    }
  }

  /** Answers the agent forwarding question `asked`, the one its card
   * showed: the answer names it (#350). */
  function decideAgentForwarding(
    asked: AgentForwardingQuestion,
    decision: AgentForwardingDecision,
  ) {
    session?.decideAgentForwarding(asked.id, decision);
    if (agentQuestion?.question.id === asked.id) agentQuestion = null;
    xterm?.focus();
  }

  /** The same for the X11 question. */
  function decideX11Forwarding(asked: X11Question, decision: X11Decision) {
    session?.decideX11Forwarding(asked.id, decision);
    if (x11Question?.question.id === asked.id) x11Question = null;
    xterm?.focus();
  }

  /** Answers the remote forward question `asked`, the one its card showed:
   * the answer names it and its forward (#350). */
  function decideRemoteForward(
    asked: RemoteForwardQuestion,
    decision: RemoteForwardDecision,
  ) {
    session?.decideRemoteForward(asked, decision);
    if (remoteQuestion?.question.id === asked.id) remoteQuestion = null;
    xterm?.focus();
  }

  function answer(answers: string[]) {
    if (prompt) session?.answer(prompt.prompt.id, answers);
    prompt = null;
    xterm?.focus();
  }

  /** Closes the session. A paste being sent stops there (#98, #353) and
   * says how far it got. */
  async function closeSession() {
    closing = true;
    closeAsked = true;
    stopOwnPaste();
    await session?.close();
  }

  function cancelLogin() {
    prompt = null;
    void closeSession();
    // Closed, Enter reconnects: the keys come back here at once.
    xterm?.focus();
  }

  const statusText = $derived(
    status.state === "connecting"
      ? status.waiting
        ? `Connecting: ${status.waiting}…`
        : "Connecting…"
      : status.state === "connected"
        ? movePending
          ? "Connected, moving once its input is sent…"
          : "Connected"
        : `Closed: ${status.reason}`,
  );

  /** The card over the terminal that takes the closed session's keys;
   * the closed bar under its backdrop is left out, as its button could not
   * be clicked (#94). */
  const closedCard = $derived(
    status.state === "closed" &&
      (status.negotiation !== null ||
        (status.offersPasswordLogin && onpasswordlogin !== undefined)),
  );

  /** The wait before the next automatic try, which the core planned when
   * the session closed (#24); null: none. */
  let retry = $state<{ seconds: number; attempt: number; of: number } | null>(
    null,
  );
  let retryTimer: ReturnType<typeof setInterval> | undefined;

  function stopCountdown() {
    clearInterval(retryTimer);
    retryTimer = undefined;
    retry = null;
  }

  /** Counts the core's wait down, then reconnects. */
  function countDown(next: { seconds: number; attempt: number; of: number }) {
    stopCountdown();
    retry = next;
    retryTimer = setInterval(() => {
      if (!retry) return;
      if (retry.seconds > 1) {
        retry = { ...retry, seconds: retry.seconds - 1 };
      } else if (!movePending && !moved) {
        // While it moves, the window it goes to counts on (#537).
        stopCountdown();
        // The automatic one follows no change of the host's address (#93).
        reconnect(true);
      }
    }, 1000);
  }

  $effect(() => {
    const now = status;
    if (now.state === "closed" && now.retry) {
      const next = now.retry;
      untrack(() => countDown(next));
    } else {
      untrack(stopCountdown);
    }
  });

  /** For reconnecting at the terminal's current size. */
  let currentSize: () => { cols: number; rows: number } = () => ({
    cols: 80,
    rows: 24,
  });
  /** Marks where the old connection's output ends in the scrollback. */
  let markReconnect: () => void = () => {};
  /** Writes the core's note on a reconnect under the marker: the profile it
   * logs in with now, or why it asks for the login (#130). */
  let noteReconnect: (note: string) => void = () => {};

  /** Enter, or a button for it: tries at once, and the automatic tries start
   * from the first again (#24). */
  function reconnectByHand() {
    if (session) void restartAutoReconnect(session.id);
    stopCountdown();
    reconnect();
  }

  /** Opens the closed session again in this terminal: a host's session
   * with the host's settings and profile as they are now (#130).
   * `automatic`: the automatic reconnect (#24), refused when the host's
   * address changed while it waited (#93). */
  function reconnect(automatic = false, confirmed: AddressChange[] = []) {
    if (!session || status.state !== "closed") return;
    const reconnecting = session;
    closing = false;
    closeAsked = false;
    status = { state: "connecting" };
    prompt = null;
    hostKey = null;
    addressQuestion = null;
    vaultQuestion = null;
    agentQuestion = null;
    x11Question = null;
    remoteQuestion = null;
    algorithms = [];
    bannerShown = false;
    logFailure = null;
    loginAnswered = null;
    forgetSessionJumps(session.id);
    backup = null;
    gitStoreFailed = null;
    backupNoticeDismissed = false;
    backupNotKept = null;
    markReconnect();
    if (recording) {
      // A recording reads the connection it started on: it cannot follow
      // this one, and stops here rather than record blind.
      recording = false;
      void recordDiscard(reconnecting.id);
      noteReconnect(
        "--- the recording was discarded: it stops at a reconnect ---",
      );
    }
    const requested = currentSize();
    reconnecting.reconnect(requested, automatic, confirmed).then(
      ({ note, record }) => {
        if (record) reconnecting.record = record;
        if (note) noteReconnect(note);
        // Closed while it still waited for an edit (#494): that close found
        // no connection.
        if (closeAsked) {
          void reconnecting.close();
          return;
        }
        // The terminal may have changed size while the shell was
        // reconnecting (the closed notice goes away at once): a resize
        // sent before the new connection existed reached the old one.
        const now = currentSize();
        if (now.cols !== requested.cols || now.rows !== requested.rows) {
          reconnecting.resize(now);
        }
      },
      (error) => {
        // Not tried: the host is gone, or no longer reached this way, or
        // its stored password waits for the user's yes (#93).
        const { reason, advice, confirm, locked } = reconnectFailure(error);
        status = {
          state: "closed",
          reason,
          offersPasswordLogin: false,
          negotiation: null,
          advice,
        };
        addressQuestion = confirm;
        // The login is stored and the vault is locked (#96).
        vaultQuestion = locked ? reason : null;
      },
    );
  }

  /** The user said yes to the address changes `asked` (#93): kept, then
   * a reconnect that names them. */
  function confirmAddress(asked: AddressChanges) {
    void acceptLoginAddress(workspace ?? NO_WORKSPACE, asked).then(
      () => {
        addressQuestion = null;
        reconnect(false, asked.changes);
      },
      (error) => {
        addressQuestion = null;
        status = {
          state: "closed",
          reason: `The new address could not be kept: ${error}`,
          offersPasswordLogin: false,
          negotiation: null,
        };
      },
    );
  }

  /** Whether "Record…" records this session now (#162). */
  let recording = $state(false);
  /** Set while Stop or Discard waits for the core. */
  let recordBusy = $state(false);

  /** Starts recording what is typed here and the prompts seen (#162). */
  async function startRecording() {
    if (!session || recording || recordBusy) return;
    recordBusy = true;
    try {
      await recordStart(session.id);
      recording = true;
    } catch (error) {
      noteReconnect(`--- not recording: ${error} ---`);
    } finally {
      recordBusy = false;
    }
  }

  /** Stops the recording: its steps open as a new, unsaved snippet. */
  async function stopRecording() {
    if (!session || !recording || recordBusy) return;
    recordBusy = true;
    try {
      const made = await recordStop(session.id);
      recording = false;
      if (made && made.steps.steps.length > 0) onrecorded?.(made);
      else noteReconnect("--- the recording stopped: nothing was typed ---");
    } catch (error) {
      noteReconnect(`--- the recording could not be stopped: ${error} ---`);
    } finally {
      recordBusy = false;
    }
  }

  /** Drops the recording and everything it held. */
  async function discardRecording() {
    if (!session || !recording || recordBusy) return;
    recordBusy = true;
    try {
      await recordDiscard(session.id);
    } finally {
      recording = false;
      recordBusy = false;
    }
  }

  /**
   * The last bytes the session sent, for the hex view (#108). It exists only
   * while the view is open, so a session nobody looks at keeps no copy of
   * what it shows; a copy only: it never holds an acknowledgement back.
   */
  let hexCapture = $state<HexCapture | null>(null);
  let hexOpen = $state(false);
  /** Whether the open view has stopped capturing (its Pause). */
  let hexPaused = $state(false);
  /** Bumped (at most every 200 ms) while the hex view is open. */
  let hexRevision = $state(0);
  let hexTimer: ReturnType<typeof setTimeout> | undefined;

  function hexChanged() {
    if (!hexOpen || hexTimer !== undefined) return;
    hexTimer = setTimeout(() => {
      hexTimer = undefined;
      hexRevision++;
    }, 200);
  }

  function toggleHex() {
    hexOpen = !hexOpen;
    hexPaused = false;
    clearTimeout(hexTimer);
    hexTimer = undefined;
    if (hexOpen) {
      hexCapture = new HexCapture();
      hexRevision++;
    } else {
      hexCapture = null;
      xterm?.focus();
    }
  }

  /** Whether the scrollback search bar is open. */
  let searching = $state(false);
  let query = $state("");
  let caseSensitive = $state(false);
  let regex = $state(false);
  /** The current match (from 0, -1: none) and how many; null: not run. */
  let results = $state<{ index: number; count: number } | null>(null);
  let searchInput = $state<HTMLInputElement>();
  /** Set up on mount: finds `query` forwards or backwards. */
  let find: (
    direction: "next" | "previous",
    incremental?: boolean,
  ) => void = () => {};
  let clearSearch: () => void = () => {};

  const resultsText = $derived(
    results === null || query === ""
      ? ""
      : results.count === 0
        ? "No results"
        : results.index < 0
          ? `${results.count} found`
          : `${results.index + 1} of ${results.count}`,
  );

  let headerWidth = $state(0);
  /** Which of the header's buttons are in its menu instead, in a narrow
   * pane: the names and the markers come first. 0: not laid out yet. */
  const folds = $derived({
    snippets: headerWidth > 0 && headerWidth < 620,
    files: headerWidth > 0 && headerWidth < 520,
    search: headerWidth > 0 && headerWidth < 360,
  });
  const offersFiles = $derived(!!onfiles && session?.transport === "ssh");
  /** Where the title's `user@` ends; 0: it names no user. */
  const userEnd = $derived(title.indexOf("@") + 1);

  /** How long what went well stays in the header; the title's tooltip and
   * screen readers keep it. */
  const NOTED_MS = 5000;
  let loginSeen = $state(false);
  $effect(() => {
    loginSeen = false;
    if (!loginAnswered || status.state !== "connected") return;
    const timer = setTimeout(() => (loginSeen = true), NOTED_MS);
    return () => clearTimeout(timer);
  });
  let backupSeen = $state(false);
  $effect(() => {
    backupSeen = false;
    if (backup?.kind !== "saved" && backup?.kind !== "unchanged") return;
    const timer = setTimeout(() => (backupSeen = true), NOTED_MS);
    return () => clearTimeout(timer);
  });
  const titleHint = $derived(
    [
      name === title ? title : `${name}: ${title}`,
      role?.name,
      loginSeen && loginAnswered
        ? `Login answered from the credential profile ${loginAnswered.profile}`
        : null,
      backupSeen && backup ? backupTitle(backup) : null,
    ]
      .filter(Boolean)
      .join("\n"),
  );

  function openSearch() {
    searching = true;
    // Once shown (or again, if already open): the input takes the keys.
    void tick().then(() => {
      searchInput?.focus();
      searchInput?.select();
    });
  }

  function closeSearch() {
    searching = false;
    results = null;
    clearSearch();
    xterm?.focus();
  }

  function onsearchkey(event: KeyboardEvent) {
    if (event.key === "Enter" || event.key === "F3") {
      event.preventDefault();
      // From the prompt upwards: what is looked for came by just now.
      find(event.shiftKey ? "next" : "previous");
    }
  }

  /** Escape closes the search from any of its controls: one clicked with
   * the mouse (Aa, say) has the keys then (#94). */
  function onsearchbarkey(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeSearch();
    }
  }

  /** The search's arrows leave the keys in its field, so Enter goes on
   * finding after a click (#94). */
  function keepSearchKeys(event: MouseEvent) {
    event.preventDefault();
  }

  // The terminal takes the keys when it comes on screen and when the
  // session closes (Enter reconnects), unless a card or the search bar
  // over it takes them. That comes a moment after the user asked (the
  // core's layout answer, say): never if the keyboard has moved since
  // (`giveKeys`, #141), so keys typed in another pane meanwhile stay there.
  // A card that could not take them as it came, or was out of sight since,
  // has them then (#653).
  $effect(() => {
    void focusRequest;
    const terminal =
      focused &&
      !prompt &&
      !hostKey &&
      !agentQuestion &&
      !x11Question &&
      !remoteQuestion &&
      !addressQuestion &&
      !vaultQuestion &&
      !ticketQuestion &&
      !closedCard &&
      !searching &&
      !pasteQuestion;
    // A question drawn by the window (closing this tab) keeps the keys:
    // this pane may become active after it took them.
    if (!focused || questionHasKeys(container)) return;
    const card = cardOver(container);
    if (!card) {
      if (terminal) giveKeys(xterm);
    } else if (!card.closest(".overlay")?.contains(document.activeElement))
      giveKeys(card);
  });

  $effect(() => onstate?.(status));

  /** Puts the terminal on screen and fits it; set up on mount. */
  let reveal: () => void = () => {};
  /** Gives up the terminal's WebGL renderer while it is out of sight. */
  let conceal: () => void = () => {};
  /** Sends text as pasted (set up on mount); see `sendText`. `alone`: the
   * paste was begun for this tab alone (outside the group), whatever the
   * tab is now. */
  let pasteText: (
    text: string,
    alone?: boolean,
    key?: string,
  ) => void = () => {};
  /** Types keys into the session (set up on mount); see `typeKeys`. */
  let typeChunks: (chunks: string[]) => void = () => {};
  /** Pastes lines into this session alone (set up on mount). */
  let sendLines: (
    lines: string[],
    lineDelayMs: number,
    token: string,
    group: boolean,
    mappedKey: boolean,
  ) => Promise<void> = async () => {};

  /**
   * Pastes `lines` (each with its line break) into this session only, as
   * one member's part of a multi-send group paste that was already planned
   * and confirmed: `lineDelayMs` apart, stopping if the session ends or
   * its tab leaves the group (#123; the shell refuses such a line too).
   * Resolves once the last line is sent (or it stopped). `token`: the
   * group plan's, which every line goes out with (#116).
   *
   * `group` false (#119): this session's part of a paste to the sessions a
   * window shows, which are not the group: the lines go out as a paste of
   * this session alone (the plan's own kind), do not stop when the tab is
   * not in the group, and Stop or a typed key stops every session's part
   * together, as for a group.
   *
   * `mappedKey` (#374): the plan is a mapped key's, as the core says: the
   * lines go out without the bracketed-paste markers.
   */
  export function pasteLines(
    lines: string[],
    lineDelayMs: number,
    token: string,
    group = true,
    mappedKey = false,
  ): Promise<void> {
    return sendLines(lines, lineDelayMs, token, group, mappedKey);
  }

  /** The core's id for the session, once it has opened. */
  export function sessionId(): number | null {
    return session?.id ?? null;
  }

  /**
   * Sends `text` to this session alone the way a paste is sent (a
   * snippet's lines, each ending in a line break): for a snippet begun
   * outside the multi-send group, which stays this tab's even if the tab
   * joined while its variables were asked (#123). Only while connected;
   * returns whether it was sent.
   */
  export function sendText(text: string): boolean {
    if (!session || status.state !== "connected") return false;
    pasteText(text, true);
    return true;
  }

  /**
   * Types `chunks` into this session as keys (a keymap string with no line
   * break, or one key's sequence alone, #101; the core gives one chunk),
   * each as its own write of typed input: it reaches the multi-send group, stops
   * a paste or a snippet's steps, and the core holds it to the rules for
   * typing, exactly like the keys themselves. Only while connected;
   * returns whether it was typed.
   */
  export function typeKeys(chunks: string[]): boolean {
    if (!session || status.state !== "connected") return false;
    typeChunks(chunks);
    return true;
  }

  /**
   * Pastes `text` for a mapped key (#101) whose text holds a line break and
   * other text, one command and its Enter included (#341):
   * the way a snippet's text goes, through `pasteText` and so the paste
   * gates (the plan, the group's plan when the tab is a member, the question
   * on a production host or a multi-line paste). `key` is the chord: the
   * core plans the text as that key's when the user's keymap maps it to
   * this very text (#375: the control characters the user wrote in it ask
   * nothing by themselves), and its lines then go out without the
   * bracketed-paste markers, so that a CLI with bracketed paste on runs
   * the line (#374). Only while connected; returns whether it was taken.
   */
  export function pasteKeys(text: string, key?: string): boolean {
    if (!session || status.state !== "connected") return false;
    pasteText(text, false, key);
    return true;
  }

  /**
   * Sends Break for a mapped key (#101), by the same command as the menu's
   * Send break. A session that has no break (a local shell, or SSH or raw
   * TCP to a host with no break sequence) says so on the terminal. Returns
   * whether the key was taken (connected).
   */
  export function sendBreakKey(): boolean {
    if (!session || status.state !== "connected") return false;
    if (hasBreak) void sendBreak();
    else
      noteReconnect(
        session.transport === "local"
          ? "--- no break on this kind of session ---"
          : "--- no break: the host sets no break sequence ---",
      );
    return true;
  }

  /** Whether the session can send a break: its own, or its host's break
   * sequence (#136). */
  const hasBreak = $derived(
    session?.transport === "serial" ||
      session?.transport === "telnet" ||
      session?.record.breakSequence !== undefined,
  );
  /** The break sequence waiting for the user's yes. */
  let breakQuestion = $state<BreakQuestion | null>(null);
  /** Whether a paste is on its way to the session (set up on mount). */
  let pasteOnItsWay: () => boolean = () => false;

  /** Sends a break; a break sequence is asked about first, unless
   * approved, and is typing: it stops a paste being sent, as a key does,
   * and is then not sent. */
  async function sendBreak(approval?: BreakApproval) {
    const to = session;
    if (!to) return;
    if (to.record.breakSequence !== undefined) {
      if (pasteRun) {
        stopPasteNow(to.id);
        return;
      }
      if (pasteOnItsWay()) {
        noteReconnect("--- break not sent: a paste is on its way ---");
        return;
      }
    }
    try {
      const asked = await to.sendBreak(approval);
      if (session === to && status.state === "connected") breakQuestion = asked;
    } catch (reason) {
      noteReconnect(`--- ${reason} ---`);
    }
  }

  function answerBreak(approval?: BreakApproval) {
    breakQuestion = null;
    if (approval) void sendBreak(approval);
    xterm?.focus();
  }

  /** The terminal's columns and rows, for the window's status line. */
  let terminalSize = $state({ cols: 80, rows: 24 });
  $effect(() => onsize?.(terminalSize));

  /** Where the header's menu of actions is open; null: closed. */
  let menuAt = $state<{ x: number; y: number } | null>(null);
  let menuButton = $state<HTMLButtonElement>();

  onDestroy(followSessionJumps());
  /** The shared connections to jump hosts it goes over (#125), from the
   * moment it is told of them until it ends. */
  const goesOver = $derived(
    session && status.state === "connected" ? jumpsOfSession(session.id) : [],
  );

  /**
   * The session's actions as things stand, for the header's menu and the
   * tab's context menu (#67). Their shortcuts are the window's (App).
   * `all`: with those the header has buttons for (the palette's).
   */
  export function actions(all = false): SessionAction[] {
    const back = () => xterm?.focus();
    const list: SessionAction[] = [];
    if (ondetails) {
      const details = ondetails;
      list.push({
        id: "details",
        label: "Details",
        title: "Show this host's details over the Hosts view",
        attributes: { "data-session-details": "" },
        run: details,
      });
    }
    if (onsaveashost) {
      const save = onsaveashost;
      list.push({
        id: "save-as-host",
        label: "Save as host…",
        title:
          "Add this device to the workspace as a host, with its address, port, jump host, legacy crypto and terminal type (no password)",
        attributes: { "data-save-as-host": "" },
        run: save,
      });
    }
    if (onfiles && offersFiles) {
      list.push({
        id: "files",
        label: "Files",
        title: "Browse this host's files over SFTP, in a tab of this window",
        run: onfiles,
      });
    }
    // The header's own buttons, while it is too narrow for them.
    if (onsnippets && (all || folds.snippets)) {
      list.push({
        id: "snippets",
        label: "Snippets",
        title: "Choose a snippet to send to this session",
        run: onsnippets,
      });
    }
    if (all || folds.search) {
      list.push({
        id: "search",
        label: "Search the scrollback",
        shortcut: "Ctrl+Shift+F",
        run: openSearch,
      });
    }
    if (onduplicate) {
      const duplicate = onduplicate;
      list.push({
        id: "duplicate",
        label: "Duplicate",
        title: "Open a second session to the same host",
        disabled: !session,
        run: () => session && duplicate(session.id),
      });
    }
    for (const move of moves) {
      const refusal = moveRefusal() ?? move.refusal?.() ?? null;
      list.push({
        id: move.id,
        label: move.label,
        shortcut: move.shortcut,
        title: refusal ?? move.title,
        disabled: refusal !== null,
        attributes: { [`data-${move.id}`]: "", ...move.attributes },
        run: move.run,
      });
    }
    list.push(
      {
        id: "select-all",
        label: "Select all",
        shortcut: "Ctrl+Shift+A",
        title: "Select the scrollback and the screen, to copy them",
        attributes: { "data-select-all": "" },
        run: () => {
          selectAll();
          back();
        },
      },
      {
        id: "clear-scrollback",
        label: "Clear scrollback",
        shortcut: "Ctrl+Shift+K",
        title:
          "Empty the scrollback above the screen (the session log keeps it)",
        attributes: { "data-clear-scrollback": "" },
        run: () => {
          clearScrollback();
          back();
        },
      },
      {
        id: "save-scrollback",
        label: "Save scrollback as text…",
        shortcut: "Ctrl+Shift+X",
        title: "Save the scrollback and the screen to a text file",
        attributes: { "data-save-scrollback": "" },
        run: () => {
          void saveScrollback();
          back();
        },
      },
      {
        id: "hex-view",
        label: "Hex view",
        checked: hexOpen,
        title:
          "Show the raw bytes this session received (offset, hex, ASCII); display only",
        attributes: { "data-hex-toggle": "" },
        run: () => {
          toggleHex();
          back();
        },
      },
    );
    if (onrecorded && session && (recording || status.state === "connected")) {
      if (recording) {
        list.push(
          {
            id: "record-stop",
            label: "Stop recording",
            title:
              "Stop, and open what was recorded as a new snippet with steps, unsaved",
            disabled: recordBusy,
            run: () => {
              void stopRecording();
              back();
            },
          },
          {
            id: "record-discard",
            label: "Discard recording",
            title: "Stop, and keep nothing of what was recorded",
            disabled: recordBusy,
            run: () => {
              void discardRecording();
              back();
            },
          },
        );
      } else {
        list.push({
          id: "record",
          label: "Record…",
          title:
            "Record the lines you type here and the prompts the device shows, as the steps of a new snippet (passwords are never recorded)",
          disabled: recordBusy,
          attributes: { "data-record-start": "" },
          run: () => {
            void startRecording();
            back();
          },
        });
      }
    }
    if (status.state === "closed") {
      list.push(
        {
          id: "reconnect",
          label: "Reconnect",
          shortcut: "Enter",
          disabled: !session,
          run: () => {
            reconnectByHand();
            back();
          },
        },
        {
          id: "new-connection",
          label: "New connection",
          title: "Close this tab and show the connect view in its place",
          run: ondismiss,
        },
      );
    } else {
      list.push({
        id: "disconnect",
        label: "Disconnect",
        disabled: !session,
        run: () => {
          void closeSession();
          back();
        },
      });
    }
    if (goesOver.length > 0) {
      list.push({
        id: "close-shared-jumps",
        label: "Close shared connections…",
        title:
          "Close the logged-in connections to jump hosts that tabs, jobs and tunnels share; asks first",
        attributes: { "data-close-shared-jumps": "" },
        run: () => void askToCloseJumps().catch(() => {}),
      });
    }
    // A local shell shows the user's own computer: it never joins (#22).
    if (ontogglegroup && session?.transport !== "local") {
      const toggle = ontogglegroup;
      list.push({
        id: "multi-send",
        label:
          groupSize === null
            ? "Join the multi-send group"
            : "Leave the multi-send group",
        shortcut: "Ctrl+Shift+M",
        title:
          groupSize === null
            ? "What you type in a member reaches every member"
            : undefined,
        attributes: {
          "data-multi-send-toggle": groupSize === null ? "join" : "leave",
        },
        run: () => {
          toggle();
          back();
        },
      });
    }
    if (groupSize !== null && onendgroup) {
      const end = onendgroup;
      list.push({
        id: "end-group",
        label: "End the multi-send group",
        attributes: { "data-end-group": "" },
        run: () => {
          end();
          back();
        },
      });
    }
    if (hasBreak && status.state === "connected") {
      list.push({
        id: "send-break",
        label: "Send break",
        title:
          session?.record.breakSequence !== undefined
            ? `Type the host's break sequence, ${session.record.breakSequence} (the console server turns it into a break on the console line)`
            : session?.transport === "telnet"
              ? "Send the telnet BREAK command (a terminal server turns it into a break on the console line)"
              : "Send a break signal on the line (to interrupt a device's boot)",
        attributes: { "data-send-break": "" },
        run: () => {
          void sendBreak();
          back();
        },
      });
    }
    // On a console port (#47, #135), or through a console server (#136).
    if (transferProtocols.length > 0 && status.state === "connected") {
      if (transferRunning) {
        list.push({
          id: "cancel-transfer",
          label: "Cancel the file transfer",
          attributes: { "data-transfer-cancel-menu": "" },
          run: () => {
            stopTransfer();
            back();
          },
        });
      } else {
        for (const direction of ["send", "receive"] as const) {
          list.push({
            id: `${direction}-file`,
            label: direction === "send" ? "Send file…" : "Receive file…",
            title:
              session?.transport === "serial"
                ? "With XMODEM, YMODEM or ZMODEM, over the console line"
                : "With XMODEM, YMODEM or ZMODEM, over this session",
            attributes: { [`data-${direction}-file`]: "" },
            run: () => {
              askTransfer(direction);
              back();
            },
          });
        }
      }
    }
    return list;
  }

  /** Selects the whole buffer, the scrollback and the screen (#105). */
  function selectAll() {
    xterm?.selectAll();
  }

  /**
   * Empties the scrollback above the screen (#105). Only the terminal's
   * own copy: what the session log recorded stays in its file.
   */
  function clearScrollback() {
    // At the end first: else xterm.js takes the terminal for scrolled up, and
    // it no longer follows the output.
    if (!xterm) return;
    showNewest(xterm);
    xterm.clear();
  }

  /**
   * Saves the scrollback and the screen as text, wrapped lines joined
   * (#105), to a file the user picks. A failure is said on the terminal.
   */
  async function saveScrollback() {
    const terminal = xterm;
    if (!terminal) return;
    const text = scrollbackText(terminal.buffer.active);
    try {
      await saveScrollbackText(text, title);
    } catch (error) {
      // Said on the terminal, unless it is gone by now.
      if (xterm === terminal)
        terminal.write(
          `\r\n\x1b[2mScrollback not saved: ${String(error)}\x1b[0m\r\n`,
        );
    }
  }

  /** The menu of a right click in the terminal, where it was clicked. */
  let pointMenu = $state<{
    x: number;
    y: number;
    entries: SessionAction[];
  } | null>(null);

  function toggleMenu(event: MouseEvent) {
    if (menuAt) {
      menuAt = null;
      return;
    }
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
    menuAt = { x: box.right, y: box.bottom + 2 };
  }

  /** Gives the terminal the font, scrollback and colours chosen. */
  let applyPreferences: (
    chosen: Preferences,
    dark: boolean,
    finding: boolean,
  ) => void = () => {};
  /** Turns keyword highlighting on or off, for the theme's colours. */
  let updateHighlights: (on: boolean, dark: boolean) => void = () => {};

  const bells = new BellScanner();

  onMount(() => {
    const chosen = untrack(() => preferences.current);
    const terminal = new Terminal({
      cursorBlink: chosen.cursorBlink,
      fontFamily: fontStack(chosen.fontFamily),
      fontSize: chosen.fontSize,
      lineHeight: chosen.lineHeight / 100,
      scrollback: chosen.scrollback,
      theme: terminalTheme(untrack(isDark)),
      // For the search addon's match highlighting and count (decorations).
      allowProposedApi: true,
      // Hyperlinks a device prints (OSC 8) open nothing: without this,
      // xterm asks with a dialog and then calls window.open, which the
      // window refuses, so the question would only mislead.
      linkHandler: { activate: () => {} },
      // Alt+click would send arrow keys to the device to move its cursor:
      // on a router's command line that edits what is being typed (#112).
      altClickMovesCursor: false,
    });
    xterm = terminal;
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    const search = new SearchAddon();
    terminal.loadAddon(search);
    const serializer = new SerializeAddon();
    terminal.loadAddon(serializer);
    terminal.open(container);
    followOutput(terminal);
    fit.fit();
    // Decoration over what the screen shows; the bytes are not touched.
    const highlights = highlightTerminal(terminal);
    updateHighlights = (on, dark) => highlights.update(on, dark);
    // For the smoke test, which reads the screen from the buffer (the WebGL
    // renderer draws no text into the page) and the highlighted cells.
    testHandles(container, { xterm: terminal, highlights });
    const webgl = webglRenderer(terminal);
    // Characters drawn before their part of the font came are drawn again.
    const fontParts = onFontPart(() => terminal.clearTextureAtlas());
    /** Input with its origin; set up below, once the session handlers are. */
    let input: TerminalInput | null = null;

    // Output is written to xterm.js whether the terminal is shown or not
    // (#102). Out of sight it is parsed without being drawn (xterm.js
    // pauses its renderer while the terminal is not on screen) and
    // acknowledged once parsed, as on screen: a session in a background
    // tab keeps being read, and logged, for as long as it runs; the
    // scrollback bounds what the terminal keeps; and its modes, alternate
    // screen and colours are right when it is shown.
    let live = false;
    /** Set while output written before the reveal is still being parsed
     * at the size it was sent for (no fitting until then). */
    let catchingUp = false;
    const deliver = (bytes: Uint8Array, consumed: () => void) => {
      terminal.write(bytes, consumed);
    };
    reveal = () => {
      if (live) return;
      live = true;
      highlights.setVisible(true);
      webgl.show();
      // Output written while hidden was sent for the terminal's size then:
      // the terminal fits its pane once it is parsed.
      catchingUp = true;
      terminal.write("", () => {
        catchingUp = false;
        fit.fit();
      });
    };
    conceal = () => {
      if (!live) return;
      live = false;
      highlights.setVisible(false);
      webgl.hide();
    };
    if (untrack(() => shown)) reveal();

    applyPreferences = (chosen, dark, finding) => {
      const options = terminal.options;
      const fontFamily = fontStack(chosen.fontFamily);
      const resized =
        options.fontFamily !== fontFamily ||
        options.fontSize !== chosen.fontSize ||
        options.lineHeight !== chosen.lineHeight / 100;
      if (options.fontFamily !== fontFamily) options.fontFamily = fontFamily;
      if (options.fontSize !== chosen.fontSize)
        options.fontSize = chosen.fontSize;
      if (options.lineHeight !== chosen.lineHeight / 100)
        options.lineHeight = chosen.lineHeight / 100;
      if (options.cursorBlink !== chosen.cursorBlink)
        options.cursorBlink = chosen.cursorBlink;
      if (options.scrollback !== chosen.scrollback)
        options.scrollback = chosen.scrollback;
      const theme = terminalTheme(dark);
      if (finding) {
        // The match found is selected: in the colour of a match, so that it
        // stands out from the others and from a selection.
        const match = getComputedStyle(document.documentElement)
          .getPropertyValue("--highlight-match-active")
          .trim();
        if (match) {
          theme.selectionBackground = match;
          theme.selectionInactiveBackground = match;
          // The scheme's text on the window's colour: the two may not match.
          const text = theme.foreground;
          if (text) theme.selectionForeground = readable(text, match);
        }
      }
      options.theme = theme;
      // A new cell size changes how many rows and columns fit.
      if (resized && live && !catchingUp) fit.fit();
    };

    // Scrollback search: matches are highlighted, the current one stands out.
    search.onDidChangeResults(
      ({ resultIndex, resultCount }) =>
        (results = { index: resultIndex, count: resultCount }),
    );
    find = (direction, incremental = false) => {
      if (query === "") {
        search.clearDecorations();
        results = null;
        return;
      }
      // The colours are the theme's --highlight-* tokens (themes.css), read
      // now: the window sets the theme on the root before this runs again.
      const style = getComputedStyle(document.documentElement);
      const token = (name: string) =>
        style.getPropertyValue(`--highlight-${name}`).trim();
      const options: ISearchOptions = {
        caseSensitive,
        regex,
        incremental,
        decorations: {
          matchBackground: token("match"),
          activeMatchBackground: token("match-active"),
          matchOverviewRuler: token("match-ruler"),
          activeMatchColorOverviewRuler: token("match-active-ruler"),
        },
      };
      try {
        if (direction === "next") search.findNext(query, options);
        else search.findPrevious(query, options);
      } catch {
        // An unfinished regular expression: no results yet.
        results = { index: -1, count: 0 };
      }
    };
    clearSearch = () => search.clearDecorations();

    // Copy and paste. Every paste (shortcut, right click, the browser's own
    // paste) and every snippet goes through `pasteText`, then the
    // terminal's own (bracketed paste, line endings), so paste safety has
    // one way in. The core plans each paste (`planPaste`): a multi-line
    // one is confirmed first (always on production hosts), showing the
    // whole text, before any line is sent; then the lines go one by one,
    // each (with its line break) as a write of its own, the host's paste
    // line delay apart. Pastes go in order, one at a time.
    const copySelection = () => {
      const text = terminal.getSelection();
      if (text) void navigator.clipboard.writeText(text).catch(() => {});
    };
    const ask = (plan: PastePlan, rules: PasteSafety) =>
      new Promise<boolean>((answer) => {
        pasteQuestion = {
          // What the question shows is the core's: control characters as
          // marks, the bracketed-paste end marker gone.
          text: plan.shown,
          lineCount: plan.lines.length,
          environment: rules.environment,
          lineDelayMs: plan.lineDelayMs,
          controls: plan.controls,
          ...controlLinesOf([plan]),
          markerRemoved: plan.markerRemoved,
          guarded: plan.guarded.map((hit) => ({ ...hit, sessions: [] })),
          answer,
        };
      });
    // Read afresh after each wait (the session may end meanwhile).
    const ended = () => disposed || closing || status.state === "closed";
    /** Says on the terminal why a paste was not sent (#112): a paste that
     * goes nowhere without a word looks as if it worked. */
    const dropped = (why: string) => {
      if (!disposed)
        terminal.write(`\r\n\x1b[2mPaste not sent: ${why}\x1b[0m\r\n`);
    };
    const closed = "the session is closed (Enter opens it again).";
    /** Plans, asks about and sends `text`; resolves to whether every line
     * of it was sent. `key`: the mapped key's chord (#374, #375). */
    const sendPaste = async (
      text: string,
      key: string | undefined,
      cancel: PasteCancel,
    ) => {
      // A session that ended takes nothing (and asks nothing).
      if (ended()) return dropped(closed);
      const cancelled = (token: string) => {
        void forgetPaste(token);
        dropped("Ctrl+C was typed while it was on its way.");
      };
      const rules = untrack(() => safety);
      // Planned by the core for this session (its own record of the host),
      // with the token every line goes out with (#116). A paste the core
      // cannot plan is not sent (it may need asking).
      const id = session?.id;
      if (id === undefined) return dropped(closed);
      const plan = await planPaste(text, rules, id, key);
      if (ended()) {
        void forgetPaste(plan.token);
        return dropped(closed);
      }
      if (cancel.cancelled) return cancelled(plan.token);
      // The device's encoding would turn each of these into `?`, which is
      // the help key on most network command lines. The core refuses the
      // plan's lines too (its token can never be approved).
      if (plan.unencodable !== "") {
        void forgetPaste(plan.token);
        return dropped(
          `the host's encoding cannot hold ${plan.unencodableShown}; each would be sent as ? (the help key).`,
        );
      }
      if (plan.confirm) {
        const send = await ask(plan, rules);
        if (!send) {
          void forgetPaste(plan.token);
          return;
        }
        if (ended()) {
          void forgetPaste(plan.token);
          return dropped(closed);
        }
        if (cancel.cancelled) return cancelled(plan.token);
        // A plan left open too long is gone from the core: say so.
        if (!(await approvePaste(plan.token)))
          return dropped("it waited too long; paste again.");
      }
      return await pasteEach(
        plan.lines,
        plan.lineDelayMs,
        false,
        plan.token,
        plan.waitPromptSecs,
        pasteName(plan.shown),
        false,
        // A mapped key's line, as the core planned it, goes as the key
        // would type it (#374): a CLI with bracketed paste on runs it.
        !plan.mappedKey,
        cancel,
      );
    };
    /** What the bar calls a paste: its first line, as the core shows it. */
    const pasteName = (shown: string) => {
      const first = shown
        .split(/\r\n|\n|\r/)
        .find((line) => line.trim() !== "");
      const text = (first ?? "").trim();
      return text.length > 40 ? `${text.slice(0, 40)}…` : text;
    };
    /**
     * Sends the lines to this session (never fanned out, #123); `group`:
     * this member's part of a group paste, which stops once its tab is no
     * longer a member. `bracketed` false: without the bracketed-paste
     * markers (a mapped key's line, #374). `cancel`: Ctrl+C typed while
     * keys were held behind it (#376), which stops it as Stop does.
     * Resolves to true once every line was sent.
     */
    const pasteEach = async (
      lines: string[],
      lineDelayMs: number,
      group: boolean,
      token: string,
      waitPromptSecs = 0,
      name = "",
      together = group,
      bracketed = true,
      cancel: PasteCancel = { cancelled: false },
    ): Promise<boolean | void> => {
      cancel.token = token;
      // One id for the paste: the core refuses all of it or none.
      const id = newPasteId();
      const sessionId = session?.id;
      // Several lines show their progress and can be stopped; one goes at
      // once. Stopping (the button, a key typed) is read between lines and
      // ends a wait for the prompt or for the delay at once.
      const shows = lines.length > 1;
      const run = { stopped: false, wake: () => {} };
      // The core watches the device's output from before the first line;
      // a host that does not wait for the prompt says so (a group paste
      // only keeps its delay: each member's prompt is its own).
      let watching = false;
      if (shows && waitPromptSecs > 0 && !group && sessionId !== undefined)
        watching = await pasteWaitBegin(sessionId).catch(() => false);
      const nap = (ms: number) =>
        new Promise<void>((resolve) => {
          const timer = setTimeout(resolve, ms);
          run.wake = () => {
            clearTimeout(timer);
            resolve();
          };
        });
      const stopHere = () => {
        run.stopped = true;
        run.wake();
        if (watching && sessionId !== undefined)
          void pasteWaitEnd(sessionId).catch(() => {});
      };
      if (shows) {
        pasteEnded = null;
        pasteRun = { name, lines: lines.length, sent: 0, waiting: false };
        // Every part stops together, in every window (#353): the core
        // holds the stop, and says it to the windows.
        const stops = pasteStops.get(token) ?? new Set<() => void>();
        stops.add(stopHere);
        pasteStops.set(token, stops);
        // A part of a paste already stopped (another member's Stop) sends
        // nothing; a paste of its own has a token of its own.
        if (together && pastesStopped.has(token)) run.stopped = true;
        stopPasteNow = (typedIn) => stopPasteEverywhere(token, typedIn);
        // Closing this member ends its own part only.
        stopOwnPaste = together ? stopHere : () => stopPasteEverywhere(token);
      }
      /** What a paste stopped before line `index` (from 0) says. */
      const stoppedText = (index: number) =>
        `Paste stopped: ${index} of ${lines.length} ${lines.length === 1 ? "line was" : "lines were"} sent.`;
      /** Says a paste ended early, on the bar and the terminal. */
      const stoppedAt = (kind: string, message: string) => {
        if (!disposed) {
          terminal.write(`\r\n\x1b[2m${message}\x1b[0m\r\n`);
          if (kind !== "stopped") pasteEnded = { kind, message };
        }
      };
      let whole = false;
      try {
        for (const [index, line] of lines.entries()) {
          if (index > 0 && !run.stopped) {
            if (watching && sessionId !== undefined) {
              if (pasteRun) pasteRun = { ...pasteRun, waiting: true };
              const waited = await pasteWaitLine(
                sessionId,
                index,
                lines[index - 1],
              ).catch(() => ({ kind: "failed" }) as const);
              if (pasteRun) pasteRun = { ...pasteRun, waiting: false };
              if (waited.kind === "timedOut")
                return stoppedAt("timedOut", waited.message);
              // A wait that did not run (cancelled without Stop, or it
              // failed) still keeps the line delay.
              if (
                (waited.kind === "cancelled" || waited.kind === "failed") &&
                !run.stopped &&
                lineDelayMs > 0
              )
                await nap(lineDelayMs);
            } else if (lineDelayMs > 0) {
              await nap(lineDelayMs);
            }
          }
          if (cancel.cancelled) run.stopped = true;
          if (run.stopped) return stoppedAt("stopped", stoppedText(index));
          // A session that ended (or a terminal gone) takes no more lines.
          if (ended())
            return dropped(
              `${closed} Lines from ${index + 1} on were not sent.`,
            );
          // A paste belongs to the group it began in: a member that left
          // gets no more of it.
          if (group && untrack(() => groupSize) === null) return;
          pastingGroup = group;
          pasteId = id;
          pasteToken = token;
          pasteSending = undefined;
          try {
            input?.paste(line, bracketed);
          } finally {
            pastingGroup = false;
            pasteId = undefined;
            pasteToken = undefined;
          }
          // The next line is handed over only once the shell has answered
          // this one (#353): a device that takes lines slowly keeps the
          // paste here, shown in the bar, where Stop and a key typed reach
          // what is not sent yet, whatever the line delay.
          const answered = pasteSending as Promise<LineAnswer> | undefined;
          pasteSending = undefined;
          const answer: LineAnswer = answered
            ? await answered
            : { kind: "sent" };
          if (answer.kind !== "sent") {
            // Not sent: stopped here or in another window, the session
            // closed or closing, or refused by the core.
            if (!run.stopped && ended() && !closing)
              return dropped(
                `${closed} Lines from ${index + 1} on were not sent.`,
              );
            if (run.stopped || answer.kind === "stopped")
              return stoppedAt("stopped", stoppedText(index));
            // Nobody stopped it: the core would not take the line.
            return stoppedAt(
              "refused",
              `Paste ended: line ${index + 1} was refused (${answer.reason}); ${index} of ${lines.length} ${lines.length === 1 ? "line was" : "lines were"} sent.`,
            );
          }
          if (pasteRun) pasteRun = { ...pasteRun, sent: index + 1 };
        }
        whole = true;
        return true;
      } finally {
        // Ended early: the core no longer counts it as being sent (#536).
        if (shows && !whole && sessionId !== undefined)
          pastePartOver(token, sessionId);
        if (shows) {
          pasteRun = null;
          stopPasteNow = () => {};
          stopOwnPaste = () => {};
          const stops = pasteStops.get(token);
          stops?.delete(stopHere);
          if (stops?.size === 0) pasteStops.delete(token);
          forgetPasteHere(token);
        }
        if (watching && sessionId !== undefined)
          void pasteWaitEnd(sessionId).catch(() => {});
      }
    };
    let pasting: Promise<void> = Promise.resolve();
    // Typed input that waits for a paste of this tab (#376): a paste is
    // planned over IPC before its first line goes, so a key typed
    // meanwhile (a mapped key typed right after a mapped line) would
    // overtake it. From the moment a paste is taken until it is sent (for
    // a group paste: until this tab's own part of it is sent), a typed key
    // is held, with the pastes it waits for; it goes once they are over,
    // in order, so F5, x, F5 sends line, x, line. If one of them was not
    // sent whole (cancelled, refused, stopped, the session closed) the
    // keys behind it are dropped and the terminal says so. A key typed
    // while a paste's bar shows still stops it (#115). Keys held for more
    // than `HELD_NOTE_MS` are said on the terminal, and Ctrl+C typed while
    // keys are held cancels the pastes they wait for (their lines not sent
    // yet), as a key does while the bar shows.
    const holds = new Set<Hold>();
    pasteOnItsWay = () => holds.size > 0;
    let held: { piece: Input; waits: Hold[] }[] = [];
    let heldNoted = false;
    let heldTimer: ReturnType<typeof setTimeout> | undefined;
    /** Sends a piece of input on (set up below with the input). */
    let sendInput: (
      piece: Input,
      run?: KeyRun,
    ) => Promise<LineAnswer> | undefined = () => undefined;
    /** Says it when the core took a typed key as Stop for a paste still
     * being sent elsewhere (#536), where no bar shows here; `answers`: the
     * key's, or those of keys released together. */
    const keysStopped = (answers: LineAnswer[]) => {
      const lost = answers.filter((answer) => answer.kind === "stopped").length;
      if (lost > 0 && !disposed)
        noteReconnect(
          `--- ${lost === 1 ? "key" : `${lost} keys`} not sent: ${lost === 1 ? "it" : "the first one"} stopped a paste still being sent ---`,
        );
    };
    const releaseHeld = () => {
      let dropped = 0;
      // Released together: if the first is taken as Stop for a paste other
      // sessions are still being sent (#536), the rest are not typing for
      // them either.
      const run: KeyRun = { stopped: false };
      const released: Promise<LineAnswer>[] = [];
      while (held.length > 0 && held[0].waits.every((hold) => hold.done)) {
        const { piece, waits } = held.shift()!;
        if (disposed) continue;
        if (ended() || waits.some((hold) => !hold.sent)) dropped += 1;
        else {
          const answered = sendInput(piece, run);
          if (answered) released.push(answered);
        }
      }
      if (released.length > 0) void Promise.all(released).then(keysStopped);
      if (dropped > 0 && !disposed)
        noteReconnect(
          `--- not sent: ${dropped === 1 ? "a key" : `${dropped} keys`} typed while a paste was on its way, as the paste was not sent whole ---`,
        );
      if (held.length === 0) {
        clearTimeout(heldTimer);
        heldTimer = undefined;
        heldNoted = false;
      }
    };
    /** Holds `piece` behind every paste on its way now. */
    const hold = (piece: Input) => {
      held.push({ piece, waits: [...holds] });
      if (heldTimer === undefined && !heldNoted)
        heldTimer = setTimeout(() => {
          heldTimer = undefined;
          if (held.length === 0 || disposed) return;
          heldNoted = true;
          // A group paste's hold has no cancel: say only that keys wait.
          const cancellable = held.every(({ waits }) =>
            waits.every((each) => each.cancellable),
          );
          noteReconnect(
            cancellable
              ? "--- keys waiting for the paste (Ctrl+C cancels it) ---"
              : "--- keys waiting for the paste ---",
          );
        }, HELD_NOTE_MS);
      // Ctrl+C cancels what the keys wait for; it goes after them if the
      // paste went anyway.
      if (piece.data === "\x03")
        for (const each of held.at(-1)!.waits) each.cancel();
    };
    /** Holds typed input until `work` is over; `work` resolves to whether
     * the paste was sent whole. */
    const holdFor = (work: Promise<boolean>, cancel?: PasteCancel) => {
      const each: Hold = {
        done: false,
        sent: false,
        cancellable: cancel !== undefined,
        cancel: () => {
          if (!cancel || cancel.cancelled) return;
          cancel.cancelled = true;
          if (cancel.token !== undefined)
            void stopPasteEverywhere(cancel.token);
        },
      };
      holds.add(each);
      void work
        .then(
          (sent) => {
            // A paste the cancel came too late for was sent: the keys
            // behind it (the Ctrl+C too) go after it. `sendPaste` and
            // `pasteEach` say false when the cancel stopped something.
            each.sent = sent;
          },
          () => {},
        )
        .finally(() => {
          each.done = true;
          holds.delete(each);
          releaseHeld();
        });
    };
    /** Queues `send`, counted in `pastes` until it is done (#84: a paste
     * in flight is never cut short by a move); typed input waits for it
     * (#376). */
    const queuePaste = (
      send: (cancel: PasteCancel) => Promise<boolean | void>,
    ) => {
      pastes += 1;
      const cancel: PasteCancel = { cancelled: false };
      const step = pasting
        .then(() => send(cancel))
        .then(
          (sent) => sent === true,
          () => false,
        );
      holdFor(step, cancel);
      pasting = step.then(() => {}).finally(() => (pastes -= 1));
      return { done: pasting, sent: step };
    };
    // This tab's own part of a group paste it began (#376), by the plan's
    // token: the group paste is over for its keys once that part is sent.
    const ownParts = new Map<
      string,
      {
        arrived: boolean;
        sent?: boolean;
        done?: (sent: boolean) => void;
        timer?: ReturnType<typeof setTimeout>;
      }
    >();
    const ownPart = (token: string) => {
      let part = ownParts.get(token);
      if (!part) {
        part = { arrived: false };
        ownParts.set(token, part);
        // Forgotten after a while whatever happens.
        setTimeout(() => ownParts.delete(token), OWN_PART_KEPT_MS);
      }
      return part;
    };
    /** Resolves once this tab's part of the group paste `token` is sent
     * (true) or ends short (false); false too if it never arrives. */
    const ownPartSent = (token: string) =>
      new Promise<boolean>((resolve) => {
        const part = ownPart(token);
        if (part.sent !== undefined) return resolve(part.sent);
        part.done = resolve;
        if (!part.arrived)
          part.timer = setTimeout(() => {
            part.done = undefined;
            resolve(false);
          }, OWN_PART_WAIT_MS);
      });
    typeChunks = (chunks) => {
      for (const chunk of chunks) terminal.input(chunk, true);
    };
    pasteText = (text: string, alone = false, key?: string) => {
      if (text === "") return;
      // A member's paste is the group's: planned once for every member.
      // Decided here, once: a paste begun outside the group stays this
      // tab's if the tab joins meanwhile (its lines never fan out, #123).
      if (!alone && untrack(() => groupSize) !== null) {
        if (!ended()) {
          const handed = ongrouppaste(text, key);
          if (handed instanceof Promise)
            holdFor(
              handed.then((sent) =>
                sent === null
                  ? false
                  : sent.own
                    ? ownPartSent(sent.token)
                    : true,
              ),
            );
        }
        return;
      }
      void queuePaste((cancel) => sendPaste(text, key, cancel));
    };
    sendLines = (lines, lineDelayMs, token, group, mappedKey) => {
      partQueued(token);
      const part = ownPart(token);
      part.arrived = true;
      clearTimeout(part.timer);
      const queued = queuePaste((cancel) =>
        pasteEach(
          lines,
          lineDelayMs,
          group,
          token,
          0,
          "",
          true,
          !mappedKey,
          cancel,
        ).finally(() => partDone(token)),
      );
      void queued.sent.then((sent) => {
        part.sent = sent;
        part.done?.(sent);
      });
      return queued.done;
    };
    const paste = async () => {
      try {
        pasteText(await navigator.clipboard.readText());
      } catch {
        // Nothing readable on the clipboard.
      }
    };
    /** What a key does in the terminal instead of reaching the device. */
    const terminalKey = (event: KeyboardEvent): (() => void) | null => {
      if (event.altKey || event.metaKey) return null;
      const ctrl = event.ctrlKey;
      const shift = event.shiftKey;
      // The keypad while the device has turned application keypad mode on
      // (DECKPAM, #109): xterm.js sends plain characters then, so the keys
      // are sent here as typed input, and each session's terminal type
      // decides in the core what reaches its device. A held key repeats. Not in
      // a closed session, where Enter reconnects (keypad Enter is a plain CR).
      const keypad =
        status.state === "connected" && terminal.modes.applicationKeypadMode
          ? applicationKeypadKey(event)
          : null;
      if (keypad) return () => terminal.input(keypad, true);
      // The key that prints the letter on the user's layout, as the app's
      // shortcuts match it, so a press is the app's or the terminal's.
      const letter = (name: string) => typedLetter(event, name);
      if (ctrl && shift && letter("c")) return copySelection;
      // Ctrl+C copies only text that is selected; otherwise it interrupts.
      if (ctrl && !shift && letter("c") && terminal.hasSelection()) {
        return () => {
          copySelection();
          terminal.clearSelection();
        };
      }
      if (ctrl && !shift && event.key === "Insert") return copySelection;
      if (ctrl && letter("v")) return () => void paste();
      if (!ctrl && shift && event.key === "Insert") return () => void paste();
      if (ctrl && shift && letter("f")) return openSearch;
      // A held key repeats: one press, one action (a save dialog each time
      // would pile up).
      if (ctrl && shift && letter("a")) {
        return () => {
          if (!event.repeat) selectAll();
        };
      }
      if (ctrl && shift && letter("k")) {
        return () => {
          if (!event.repeat) clearScrollback();
        };
      }
      if (ctrl && shift && letter("x")) {
        return () => {
          if (!event.repeat) void saveScrollback();
        };
      }
      // Ctrl-^ (Cisco's escape): xterm.js sends nothing for Ctrl+Shift+6,
      // so the byte is sent here, as typed input (it reaches the group and
      // stops a snippet's steps like any key). The key that prints ^ with
      // Ctrl held, or the physical 6 key with Ctrl+Shift, on any layout;
      // Ctrl+6 alone is xterm.js's. One press, one byte.
      if (ctrl && (event.key === "^" || (shift && event.code === "Digit6"))) {
        return () => {
          if (!event.repeat) terminal.input("\x1e", true);
        };
      }
      return null;
    };
    /** The key whose press was taken, so that its keypress and keyup are. */
    let taken: string | null = null;
    terminal.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") {
        if (taken === null || event.code !== taken) return true;
        if (event.type === "keyup") taken = null;
        return false;
      }
      // The key after "send the next key as it is" (#101): xterm.js sends
      // it as it does any key, whatever the app does with it otherwise
      // (Ctrl+V is then ^V, not a paste).
      if (isRawKey(event)) return true;
      const action = terminalKey(event);
      if (!action) return true;
      // Also keeps the browser from pasting a second time by itself.
      event.preventDefault();
      taken = event.code;
      action();
      return false;
    });
    // The browser's own paste (its context menu) is taken from xterm.js.
    const onpaste = (event: ClipboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      pasteText(event.clipboardData?.getData("text/plain") ?? "");
    };
    // Text the system enters into the terminal's text box (an input
    // method, dictation, clipboard history, a tool that types for the user:
    // an `input` event, #187) is a paste when it holds a line break: planned
    // and asked about as one, never sent as typed (the core refuses several
    // lines marked typed). A composed character or word goes on as typed.
    const oninput = (event: Event) => {
      const data = (event as InputEvent).data;
      if (!data || !/[\r\n]/.test(data)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.target instanceof HTMLTextAreaElement) event.target.value = "";
      pasteText(data);
    };
    // Copy-on-select copies what the mouse selects (not a search match),
    // when the button is released, wherever the drag ends. (Copying later,
    // outside the click, is refused by the webview.)
    const onmouseup = (event: MouseEvent) => {
      if (event.button !== 0) return;
      if (untrack(() => preferences.current.copyOnSelect)) copySelection();
    };
    const onmousedown = (event: MouseEvent) => {
      if (event.button !== 0) return;
      window.addEventListener("mouseup", onmouseup, { once: true });
    };
    const oncontextmenu = (event: MouseEvent) => {
      event.preventDefault();
      if (untrack(() => preferences.current.rightClickPaste)) {
        void paste();
        return;
      }
      // A program on the device that asked for the mouse gets the click.
      if (terminal.modes.mouseTrackingMode !== "none" && !event.shiftKey)
        return;
      const back = () => terminal.focus();
      pointMenu = {
        x: event.clientX,
        y: event.clientY,
        entries: [
          {
            id: "copy",
            label: "Copy",
            shortcut: "Ctrl+Shift+C",
            disabled: !terminal.hasSelection(),
            run: () => {
              copySelection();
              back();
            },
          },
          {
            id: "paste",
            label: "Paste",
            shortcut: "Ctrl+Shift+V",
            disabled: untrack(() => status.state) !== "connected",
            run: () => {
              void paste();
              back();
            },
          },
          {
            id: "select-everything",
            label: "Select all",
            shortcut: "Ctrl+Shift+A",
            run: () => {
              selectAll();
              back();
            },
          },
          {
            id: "find",
            label: "Search the scrollback",
            shortcut: "Ctrl+Shift+F",
            run: openSearch,
          },
        ],
      };
    };
    // Ctrl+scroll sizes the font (every terminal's: it is a preference). A
    // mouse wheel's notch is one step; a touchpad's small steps add up.
    let wheel = 0;
    const onwheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      event.stopPropagation();
      const delta =
        event.deltaMode === WheelEvent.DOM_DELTA_PIXEL
          ? event.deltaY
          : event.deltaY * 40;
      if (Math.sign(delta) !== Math.sign(wheel)) wheel = 0;
      wheel += delta;
      if (Math.abs(wheel) < 40) return;
      void zoomFont(wheel < 0 ? "in" : "out");
      wheel = 0;
    };
    container.addEventListener("paste", onpaste, { capture: true });
    container.addEventListener("input", oninput, { capture: true });
    container.addEventListener("mousedown", onmousedown, { capture: true });
    container.addEventListener("contextmenu", oncontextmenu);
    container.addEventListener("wheel", onwheel, {
      capture: true,
      passive: false,
    });

    let disposed = false;
    /** Set while one of this member's lines of a group paste goes out. */
    let pastingGroup = false;
    let pasteId: number | undefined;
    /** The plan's token the pasted line going out now carries (#116). */
    let pasteToken: string | undefined;
    /** The shell's answer for the pasted line just handed over (#353). */
    let pasteSending: Promise<LineAnswer> | undefined;
    /** Stops listening for input the core did not send. */
    let disposeRefused = () => {};
    const encoder = new TextEncoder();
    const size = () => ({ cols: terminal.cols, rows: terminal.rows });
    currentSize = size;
    markReconnect = () =>
      terminal.write("\r\n\x1b[2m--- reconnecting ---\x1b[0m\r\n");
    noteReconnect = (note) => terminal.write(`\x1b[2m${note}\x1b[0m\r\n`);
    // Input the core did not send (a paste whose plan is gone or whose
    // session changed, text that is no typing) is said here (#116).
    const stopRefused = onInputRefused((refused) => {
      if (refused.id === session?.id)
        noteReconnect(`--- not sent: ${refused.reason} ---`);
    });
    // A paste stopped in another window (a group paste's members shown
    // there) or by the core ends its parts here at once (#353).
    const stopHeard = onPasteStopped(stopPasteHere);
    disposeRefused = () => {
      void stopRefused.then((unlisten) => unlisten());
      void stopHeard.then((unlisten) => unlisten());
    };

    // Every input goes to the shell with its origin (#34, #123), which
    // routes it: only typed keys fan out to the multi-send group. A paste
    // reaches the group only as a group paste (each member's lines through
    // its own terminal); the terminal's replies and mouse reports depend on
    // this terminal's screen and go to this session only.
    input = terminalInput(terminal, (piece) => {
      const { data, binary, origin } = piece;
      // Text marked typed that is no typing (an input method's commit of
      // several lines, a long one) is a paste (#187): planned and asked
      // about, never sent as typed (the core would refuse it).
      if (origin === "typed" && !binary && !isTyping(data)) {
        pasteText(data);
        return;
      }
      // A key typed while a paste is being sent stops it, as it stops a
      // snippet's steps, and is not sent (#115). With no paste running here,
      // the core takes the key as that Stop while a paste to several
      // sessions, or to one the key would reach, is being sent (#536,
      // `sendInput`).
      if (origin === "typed" && !binary && pasteRun) {
        stopPasteNow(session?.id);
        return;
      }
      // A key typed while a paste is planned or on its way goes after it
      // (#376).
      if (origin === "typed" && !binary && holds.size > 0) {
        hold(piece);
        return;
      }
      sendInput(piece);
    });
    sendInput = ({ data, binary, origin }: Input, run?: KeyRun) => {
      // A closed session keeps its scrollback; Enter reconnects it.
      if (status.state === "closed") {
        // Any key stops the automatic tries; Enter reconnects at once.
        if (data === "\r") reconnectByHand();
        else {
          if (session) void stopAutoReconnect(session.id);
          stopCountdown();
        }
        return undefined;
      }
      const bytes = binary
        ? // One character per byte (some mouse reports).
          Uint8Array.from(data, (char) => char.charCodeAt(0))
        : encoder.encode(data);
      const group = origin === "pasted" && pastingGroup;
      const paste = pasteId;
      const token = origin === "pasted" ? pasteToken : undefined;
      const send = (): Promise<LineAnswer> | undefined => {
        // Only a connected session shares (input while connecting is
        // dropped by the core anyway, and must not reach the other members).
        if (status.state !== "connected") {
          session?.write(bytes);
          return undefined;
        }
        if (group) return session?.input(bytes, "group-paste", paste, token);
        return session?.input(
          bytes,
          origin,
          origin === "pasted" ? paste : undefined,
          token,
          run,
        );
      };
      if (session) {
        const answered = send();
        if (origin === "typed" && !run && answered)
          void answered.then((answer) => keysStopped([answer]));
        // The paste waits for the shell's answer before its next line.
        if (origin === "pasted" && paste !== undefined) pasteSending = answered;
        return answered;
      }
      unsent.push(() => void send());
      return undefined;
    };
    // For the smoke test, which checks where input came from.
    testHandles(container, { input });
    terminalSize = size();
    terminal.onResize((newSize) => {
      terminalSize = { cols: newSize.cols, rows: newSize.rows };
      session?.resize(newSize);
    });
    const resizeObserver = new ResizeObserver(() => {
      if (!catchingUp) fit.fit();
    });
    resizeObserver.observe(container);

    // A session moved here (#84): what the window giving it up showed
    // comes first, then its output from then on.
    const adopted = untrack(() => source);
    if (adopted.kind === "adopt") terminal.write(adopted.snapshot ?? LOST_LINE);
    /** Whether a state arrived here yet (it is newer than a taken one). */
    let stateSeen = false;
    giveUp = async () => {
      if (!session || moved || moveRefusal() !== null) return null;
      const giving = session;
      // Pasted lines go to the shell one call at a time (#220), so a paste
      // can be done here before its last line is sent: the move waits, up
      // to `MOVE_WAIT_MS`, and ends with its reason if the session closes
      // or the queue does not drain. A second call meanwhile gets null
      // (`moveRefusal` says why).
      movePending = true;
      moveEnded = null;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const outcome = await Promise.race([
          giving.drained().then(() => "sent"),
          new Promise<string>((resolve) => {
            timer = setTimeout(() => resolve("slow"), MOVE_WAIT_MS);
          }),
          new Promise<string>((resolve) => {
            onMoveClosed = () => resolve("closed");
          }),
        ]);
        if (outcome !== "sent") {
          moveEnded =
            outcome === "closed"
              ? "The session closed before its input was sent, so it did not move."
              : `Its input was not sent within ${MOVE_WAIT_MS / 1000} seconds, so the session did not move.`;
          return null;
        }
        await giving.release();
        await new Promise<void>((resolve) => terminal.write("", resolve));
        // A paste or a question may have begun meanwhile: it stays here.
        movePending = false;
        const blocked = moveRefusal() !== null;
        movePending = true;
        if (blocked) {
          await giving.reattach().catch(() => {});
          return null;
        }
        moved = true;
        return {
          id: giving.id,
          snapshot: serializer.serialize() + unserializedModes(terminal),
        };
      } finally {
        clearTimeout(timer);
        onMoveClosed = null;
        movePending = false;
      }
    };
    const requestedSize = size();
    /** The ticket for the log file's name when it has a `{ticket}`: asked
     * before the session opens. `undefined`: this pane was closed while
     * the question was open. */
    const ticketAsked = async (): Promise<string | null | undefined> => {
      if (source.kind !== "target") return null;
      const needed = await logTicketNeeded(source.target).catch(() => false);
      if (disposed) return undefined;
      if (!needed) return null;
      return new Promise((resolve) => {
        ticketQuestion = {
          answer: (ticket) => {
            ticketQuestion = null;
            resolve(ticket);
          },
        };
      });
    };
    ticketAsked()
      .then((ticket) =>
        ticket === undefined
          ? null
          : openSession(
              source,
              untrack(() => tab),
              requestedSize,
              {
                // Acknowledged once xterm.js has parsed it, so a flood of output
                // never queues up faster than the terminal can show it.
                onOutput: (bytes, consumed) => {
                  onactivity?.();
                  // Read from the bytes as they arrive, shown or not.
                  if (preferences.current.bell !== "off" && bells.feed(bytes))
                    onbell?.();
                  if (status.state === "connecting") bannerShown = true;
                  if (hexCapture && !hexPaused) {
                    hexCapture.push(bytes);
                    hexChanged();
                  }
                  deliver(bytes, consumed);
                },
                onState: (state) => {
                  stateSeen = true;
                  status = state;
                  if (state.state === "closed") onMoveClosed?.();
                  // Open again however it reconnected: pastes go again.
                  // Not for what it waits for (#413), or its end: that
                  // comes after the connecting state, perhaps after a
                  // close was asked.
                  if (
                    state.state === "connecting" &&
                    state.waiting === undefined
                  )
                    closing = false;
                  if (state.state !== "connecting") {
                    prompt = null;
                    hostKey = null;
                    agentQuestion = null;
                    x11Question = null;
                    remoteQuestion = null;
                  }
                  // Nothing is pasted into a session that ended.
                  if (state.state === "closed" && pasteQuestion) {
                    pasteQuestion.answer(false);
                    pasteQuestion = null;
                    dropped("the session closed while it was asked about.");
                  }
                  // Nor are a snippet's steps run on it.
                  if (state.state === "closed" && stepsQuestion) {
                    stepsQuestion.answer(false);
                    stepsQuestion = null;
                  }
                  if (state.state === "closed") breakQuestion = null;
                },
                onPrompt: (asked) =>
                  (prompt = { prompt: asked, key: ++prompts }),
                onHostKey: (question) =>
                  (hostKey = { question, key: ++prompts }),
                onAgentForwarding: (question) =>
                  (agentQuestion = { question, key: ++prompts }),
                onX11Forwarding: (question) =>
                  (x11Question = { question, key: ++prompts }),
                onRemoteForward: (question) =>
                  (remoteQuestion = { question, key: ++prompts }),
                onAlgorithms: (agreed) => (algorithms = agreed),
                onLogFailure: (reason) => (logFailure = reason),
                onBackup: (outcome) => {
                  // Said in a bar of its own; the marker waits for the start.
                  if (outcome.kind === "notKept") {
                    backupNotKept = outcome.reason;
                    return;
                  }
                  if (outcome.kind === "gitStore") {
                    gitStoreFailed =
                      outcome.outcome.kind === "failed"
                        ? outcome.outcome.reason
                        : null;
                    return;
                  }
                  backup = outcome;
                  // Every window refreshes its config views on the shell's
                  // config-saved (#78), this one included.
                  backupNoticeDismissed = false;
                },
              },
              ticket,
            ),
      )
      .then(
        (opened) => {
          if (!opened) return;
          if (disposed) {
            opened.discard();
            return;
          }
          session = opened;
          for (const send of unsent.splice(0)) send();
          // What it reported to the window before, unless newer events
          // (those that waited for this window) said otherwise (#86).
          const taken = opened.taken;
          if (taken) {
            if (taken.state && !stateSeen) status = taken.state;
            if (taken.algorithms && algorithms.length === 0)
              algorithms = taken.algorithms;
            logFailure ??= taken.logFailure;
            loginAnswered ??= taken.loginAnswered;
            if (taken.backup?.kind !== "gitStore") backup ??= taken.backup;
          }
          // The window may have been resized while the session was opening;
          // a session moved here learns this terminal's size whatever it is.
          const current = size();
          if (
            adopted.kind === "adopt" ||
            current.cols !== requestedSize.cols ||
            current.rows !== requestedSize.rows
          ) {
            opened.resize(current);
          }
          // Opened a while after it was asked for: not over a move since.
          if (untrack(() => focused)) giveKeys(cardOver(container) ?? terminal);
        },
        (error) => {
          unsent = [];
          status = {
            state: "closed",
            reason: String(error),
            offersPasswordLogin: false,
            negotiation: null,
          };
        },
      );

    return () => {
      // A paste still in flight here goes no further (#353): its own, in
      // the core too; a part of a paste to several sessions, here.
      stopOwnPaste();
      disposed = true;
      ticketQuestion?.answer(undefined);
      pasteQuestion?.answer(false);
      container.removeEventListener("paste", onpaste, { capture: true });
      container.removeEventListener("input", oninput, { capture: true });
      disposeRefused();
      container.removeEventListener("mousedown", onmousedown, {
        capture: true,
      });
      window.removeEventListener("mouseup", onmouseup);
      container.removeEventListener("contextmenu", oncontextmenu);
      container.removeEventListener("wheel", onwheel, { capture: true });
      resizeObserver.disconnect();
      // Gone with its terminal: it can no longer be reconnected. A session
      // moved to another window lives on there; one moved here that could
      // not be shown goes with this terminal too.
      if (!moved) {
        if (session) session.discard();
        else if (adopted.kind === "adopt") discardSession(adopted.id);
      }
      stopCountdown();
      clearTimeout(hexTimer);
      fontParts();
      highlights.dispose();
      input?.dispose();
      webgl.dispose();
      terminal.dispose();
    };
  });

  // Declared after onMount, so that the terminal exists when it first runs.
  $effect(() => {
    if (shown) reveal();
    else conceal();
  });

  $effect(() => applyPreferences(preferences.current, isDark(), searching));

  $effect(() => {
    void highlighting.version;
    updateHighlights(preferences.current.highlighting, isDark());
  });

  // A changed option (or theme: the match colours) searches again from
  // where the search is.
  $effect(() => {
    void caseSensitive;
    void regex;
    void palette();
    // After the window's own effect has set the root's theme (the colours
    // are read from it), so on the next frame.
    const frame = requestAnimationFrame(() => {
      if (untrack(() => searching)) untrack(() => find("previous", true));
    });
    return () => cancelAnimationFrame(frame);
  });
</script>

{#snippet environmentWord(environment: Environment)}
  <span
    class="marker environment {environment}"
    data-environment-badge={environment}
    title={environment === "production"
      ? "A production device: a paste with a line break always asks first"
      : `Marked as ${ENVIRONMENT_NAMES[environment].toLowerCase()}`}
    >{ENVIRONMENT_NAMES[environment]}</span
  >
{/snippet}

<div
  class="session"
  class:grouped={groupSize !== null}
  data-environment={safety.environment}
  data-session-environment={safety.environment ?? "none"}
  data-multi-send={groupSize === null
    ? undefined
    : status.state === "connected"
      ? "receiving"
      : "not-receiving"}
>
  <header data-session-header bind:clientWidth={headerWidth}>
    {#if safety.environment === "production"}
      {@render environmentWord("production")}
    {/if}
    {#if role}
      <span class="role" data-session-role={role.id} title={role.name}>
        <RoleIcon {role} />
      </span>
    {/if}
    <!-- As a prompt: who, on which device, at which address, through what. -->
    <span class="title" title={titleHint}
      >{#if userEnd > 0}<span class="user">{title.slice(0, userEnd)}</span
        >{/if}<span class="device">{title.slice(userEnd)}</span></span
    >
    <!-- Each part is shown whole or not at all. -->
    <span class="extras">
      {#if address}
        <span class="detail" data-session-address>{address}</span>
      {/if}
      {#if jumpHost}
        <span
          class="detail"
          data-session-jump-host={jumpHost}
          title="Reached through the jump host {jumpHost}"
          >via {fileStem(jumpHost)}</span
        >
      {/if}
      {#if goesOver.length > 0}
        <span
          class="detail"
          data-session-shared-jump={goesOver
            .map((jump) => jump.jumpHost)
            .join(" ")}
          title={`Over a shared connection to ${goesOver.map(jumpText).join("; and to ")}. Closing it ends this session.`}
          >shared connection</span
        >
      {/if}
      {#if session?.record.proxy}
        {@const proxy = session.record.proxy}
        <span
          class="detail"
          data-session-proxy={proxy}
          title={jumpHost
            ? `The first jump host is reached through the proxy ${proxy}`
            : `Reached through the proxy ${proxy}`}>via proxy {proxy}</span
        >
      {/if}
      {#if backup}
        <span
          class="marker backup {backup.kind}"
          class:visually-hidden={backupSeen}
          data-login-backup={backup.kind}
          data-version={backup.kind === "saved" || backup.kind === "unchanged"
            ? backup.version
            : undefined}
          title={backupTitle(backup)}
        >
          {backup.kind === "saved" || backup.kind === "unchanged"
            ? "Backed up"
            : backup.kind === "started"
              ? "Backing up"
              : backup.kind === "asking"
                ? "Back up?"
                : "Not backed up"}
        </span>
      {/if}
    </span>
    {#if session}
      <!-- SSH is what is expected: said to screen readers only. -->
      <span
        class={session.transport === "ssh" ? "visually-hidden" : "protocol"}
        data-session-protocol={session.transport}
        >{TRANSPORT_NAMES[session.transport]}</span
      >
    {/if}
    {#if safety.environment && safety.environment !== "production"}
      {@render environmentWord(safety.environment)}
    {/if}
    {#if session?.record.insecure}
      <span
        class="marker unencrypted"
        data-insecure
        title={session.record.insecure}
      >
        Insecure
      </span>
    {/if}
    {#if status.state === "connected" && status.agentForwarded}
      <span
        class="marker forwarded"
        data-agent-forwarded
        title="Your SSH agent is forwarded to this device now, as you approved: anyone with administrator rights on it can use the keys in your agent while this session is open"
      >
        Agent forwarded
      </span>
    {/if}
    {#if session && status.state === "connected"}
      <X11Marker sessionId={session.id} onstopped={() => xterm?.focus()} />
    {/if}
    {#if loginAnswered && status.state === "connected"}
      <span
        class="marker answered"
        class:visually-hidden={loginSeen}
        data-login-answered={loginAnswered.enable
          ? "enable"
          : loginAnswered.password
            ? "password"
            : "username"}
        title={loginAnswered.enable
          ? `The device's username and password questions, and its enable password question, were answered from the credential profile ${loginAnswered.profile}`
          : loginAnswered.password
            ? `The device's username and password questions were answered from the credential profile ${loginAnswered.profile}`
            : `The device's username question was answered from the credential profile ${loginAnswered.profile}`}
      >
        {loginAnswered.enable ? "Login and enable answered" : "Login answered"}
      </span>
    {/if}
    {#if session?.record.localEcho}
      <span
        class="marker unencrypted"
        data-local-echo
        title="Local echo is on: this app shows what you type, as the host's settings say. What you type while the device's last line asks for a password is neither shown nor logged; any other secret you type is"
      >
        Local echo
      </span>
    {/if}
    {#if session && !session.encrypted}
      <span
        class="marker unencrypted"
        data-unencrypted
        title={jumpHost
          ? `${session.transport === "raw" ? "Raw TCP" : "Telnet"}: everything this session sends, passwords included, crosses the network unencrypted from the jump host ${jumpHost} to the device`
          : `Everything this session sends, passwords included, crosses the network unencrypted (${session.transport === "raw" ? "raw TCP" : "telnet"})`}
      >
        Unencrypted
      </span>
    {/if}
    {#if status.state === "connected" && legacy.length > 0}
      <span
        class="marker legacy"
        data-legacy-crypto={legacy.map((a) => a.legacy.join(",")).join(";")}
        data-sha1-login={legacy.find((a) => a.sha1Login)?.sha1Login}
        title={`Outdated algorithms in use:\n${legacyTitle}`}
      >
        Legacy crypto
      </span>
    {/if}
    {#if groupSize !== null}
      <span
        class="marker multi-send"
        data-multi-send-bar
        data-group-size={groupSize}
        title={groupSize === 1
          ? "In the multi-send group: no other member yet"
          : `In the multi-send group: typing reaches all ${groupSize} sessions of the group (Ctrl+Shift+M leaves it)`}
      >
        Multi-send {groupSize}
        {#if status.state !== "connected"}
          <span
            class="not-receiving"
            data-not-receiving
            title="Not receiving while {status.state === 'closed'
              ? 'disconnected'
              : 'connecting'}">· not receiving</span
          >
        {:else}
          <MultiSendWaiting sessionId={session?.id ?? null} />
        {/if}
      </span>
    {/if}
    {#if recording}
      <span
        class="marker recording"
        data-recording
        title="Recording what you type here and the prompts the device shows: Stop opens it as a new snippet with steps, unsaved. Passwords are never recorded."
      >
        <span class="recording-dot" aria-hidden="true"></span>
        Recording
        <button
          type="button"
          class="record-action"
          data-recording-stop
          disabled={recordBusy}
          onmousedown={(event) => event.preventDefault()}
          onclick={() => {
            void stopRecording();
            xterm?.focus();
          }}>Stop</button
        >
        <button
          type="button"
          class="record-action"
          data-recording-discard
          disabled={recordBusy}
          onmousedown={(event) => event.preventDefault()}
          onclick={() => {
            void discardRecording();
            xterm?.focus();
          }}>Discard</button
        >
      </span>
    {/if}
    <ForwardsMarker sessionId={session?.id ?? null} />
    {#if logFailure}
      <span
        class="marker log-off"
        data-log-failed-marker
        title="The session log cannot be written: {logFailure}"
      >
        Not logging
      </span>
    {/if}
    <span
      class="status"
      class:quiet={status.state === "connected"}
      role="status"
      title={statusText}
      data-session-waiting={status.state === "connecting"
        ? (status.waiting ?? undefined)
        : undefined}
      >{#if status.state === "connected"}<span class="visually-hidden"
          >{statusText}</span
        >{:else}<span
          class="state-mark {status.state === 'closed'
            ? 'disconnected'
            : status.state}"
          aria-hidden="true"
        ></span>{statusText}{/if}</span
    >
    {#if offersFiles && !folds.files}
      <button
        type="button"
        class="tool"
        data-header-files
        title="Browse this host's files over SFTP, in a tab of this window"
        onmousedown={(event) => event.preventDefault()}
        onclick={onfiles}>Files</button
      >
    {/if}
    {#if onsnippets && !folds.snippets}
      <button
        type="button"
        class="tool"
        data-header-snippets
        title="Choose a snippet to send to this session"
        onmousedown={(event) => event.preventDefault()}
        onclick={onsnippets}>Snippets</button
      >
    {/if}
    {#if !folds.search}
      <button
        type="button"
        class="menu-button"
        data-header-search
        aria-label="Search the scrollback"
        title="Search the scrollback (Ctrl+Shift+F)"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (searching ? closeSearch() : openSearch())}
        ><Search size={15} aria-hidden="true" /></button
      >
    {/if}
    <button
      class="menu-button"
      data-session-menu
      aria-label="Session actions"
      title="Session actions (also on the tab's context menu)"
      aria-haspopup="menu"
      aria-expanded={menuAt !== null}
      bind:this={menuButton}
      onmousedown={(event) => event.preventDefault()}
      onclick={toggleMenu}><Ellipsis size={16} aria-hidden="true" /></button
    >
  </header>
  {#if menuAt}
    <SessionMenu
      entries={actions()}
      x={menuAt.x}
      y={menuAt.y}
      alignRight
      opener={menuButton}
      onclose={() => {
        menuAt = null;
        xterm?.focus();
      }}
    />
  {/if}
  {#if pointMenu}
    <SessionMenu
      entries={pointMenu.entries}
      x={pointMenu.x}
      y={pointMenu.y}
      onclose={() => {
        pointMenu = null;
        xterm?.focus();
      }}
    />
  {/if}
  <div class="body" data-group-frame={groupSize !== null ? "" : undefined}>
    <div class="terminal" bind:this={container}></div>
    {#if hexOpen && hexCapture}
      <!-- Below the terminal, which shrinks and refits: both stay visible. -->
      <HexView
        capture={hexCapture}
        revision={hexRevision}
        paused={hexPaused}
        ontogglepause={() => (hexPaused = !hexPaused)}
        onclose={toggleHex}
      />
    {/if}
    {#if groupSize !== null}
      <!-- A dashed frame in the multi-send colour, inside production's red
           frame: the terminal of a member cannot pass for any other, and a
           production member shows both (#117). -->
      <div class="group-frame" aria-hidden="true"></div>
      {#if focused && groupProduction > 0}
        <div class="group-warning" data-group-warning role="status">
          Multi-send holds {groupProduction} production
          {groupProduction === 1 ? "device" : "devices"}: what you type here
          reaches {groupProduction === 1 ? "it" : "them"}
        </div>
      {/if}
    {/if}
    {#if searching}
      <!-- Escape from any of its controls (the bar's own key, not a widget's). -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <form
        class="search"
        role="search"
        data-terminal-search
        onkeydown={onsearchbarkey}
        onsubmit={(event) => {
          event.preventDefault();
          find("previous");
        }}
      >
        <input
          class="compact"
          name="search"
          aria-label="Search the scrollback"
          placeholder="Search"
          autocomplete="off"
          spellcheck="false"
          bind:this={searchInput}
          bind:value={query}
          oninput={() => find("previous", true)}
          onkeydown={onsearchkey}
        />
        <span class="results" data-search-results aria-live="polite"
          >{resultsText}</span
        >
        <label title="Match case">
          <input
            type="checkbox"
            name="search-case"
            bind:checked={caseSensitive}
          />
          Aa
        </label>
        <label title="Regular expression">
          <input type="checkbox" name="search-regex" bind:checked={regex} />
          .*
        </label>
        <button
          type="button"
          class="compact"
          data-search="previous"
          title="Match above (Enter)"
          aria-label="Previous match"
          onmousedown={keepSearchKeys}
          onclick={() => find("previous")}>&uarr;</button
        >
        <button
          type="button"
          class="compact"
          data-search="next"
          title="Match below (Shift+Enter)"
          aria-label="Next match"
          onmousedown={keepSearchKeys}
          onclick={() => find("next")}>&darr;</button
        >
        <button
          type="button"
          class="compact"
          data-search="close"
          title="Close (Escape)"
          aria-label="Close the search"
          onclick={closeSearch}>&times;</button
        >
      </form>
    {/if}
    {#if nextKeyArmed}
      <div class="steps-run" role="status" data-next-key-hint>
        <span class="reason">The next key is sent as it is</span>
        <span class="hint"
          >Click, change tab or press the same key again to cancel</span
        >
      </div>
    {/if}
    {#if pasteRun}
      <div
        class="steps-run paste-run"
        role="status"
        data-paste-run
        data-paste-sent={pasteRun.sent}
        data-paste-total={pasteRun.lines}
        data-paste-waiting={pasteRun.waiting}
      >
        <span class="reason"
          >Pasting{" "}{#if pasteRun.name}<strong>{pasteRun.name}</strong
            >:{" "}{/if}{pasteProgress}{#if pasteRun.waiting}<span
              class="answered"
              data-paste-waiting-text>; waiting for the prompt</span
            >{/if}</span
        >
        <span class="hint">Typing stops it</span>
        <button data-paste-stop onclick={stopPaste}>Stop</button>
      </div>
    {:else if pasteEnded}
      <div
        class="steps-run paste-run failed"
        role="status"
        data-paste-ended={pasteEnded.kind}
      >
        <span class="reason">{pasteEnded.message}</span>
        <button
          data-paste-dismiss
          onclick={() => {
            pasteEnded = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if stepsRun}
      <div
        class="steps-run"
        role="status"
        data-steps-run={stepsRun.snippet}
        data-steps-step={stepsRun.index + 1}
      >
        <span class="reason"
          ><strong>{stepsRun.snippet}</strong>, step {stepsRun.index + 1} of
          {stepsRun.count}: {stepsRun.doing}{#if stepsRun.answered}<span
              class="answered"
              data-steps-answered>; answered {stepsRun.answered}</span
            >{/if}{#if stepsRun.kept}<span class="answered" data-steps-kept
              >; kept {stepsRun.kept}</span
            >{/if}</span
        >
        <span class="hint">Typing stops it</span>
        <button data-steps-stop onclick={stopRun}>Stop</button>
      </div>
    {:else if stepsEnded}
      <div
        class="steps-run"
        class:failed={stepsEnded.kind !== "finished"}
        role="status"
        data-steps-ended={stepsEnded.kind}
      >
        <span class="reason"
          ><strong>{stepsEnded.snippet}</strong>: {stepsEnded.message}</span
        >
        <button
          data-steps-dismiss
          onclick={() => {
            stepsEnded = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if zmodemOffer && !transferRunning && status.state === "connected"}
      <div class="transfer offer" role="alert" data-zmodem-offer={zmodemOffer}>
        <span class="reason"
          >{zmodemOffer === "receive"
            ? "The device started sz to send files with ZMODEM. Receive them?"
            : "The device started rz to receive files with ZMODEM. Send it files?"}</span
        >
        <button data-zmodem-accept onclick={acceptZmodem}
          >{zmodemOffer === "receive" ? "Receive…" : "Send…"}</button
        >
        <button data-zmodem-refuse onclick={refuseOffer}>Refuse</button>
      </div>
    {/if}
    {#if transfer?.question && transferRunning}
      {#key transfer.question.id}
        <TransferQuestionCard
          question={transfer.question}
          protocol={transfer.protocol}
          onanswer={answerQuestion}
        />
      {/key}
    {/if}
    {#if transfer}
      <div
        class="transfer"
        class:failed={transfer.state.kind === "failed" ||
          transfer.state.kind === "cancelled"}
        role="status"
        data-transfer={transfer.state.kind}
        data-transfer-direction={transfer.direction}
        data-transfer-blocks={transfer.blocks}
        data-transfer-retries={transfer.retries}
      >
        <span class="reason" data-transfer-text>{transferText(transfer)}</span>
        {#if transferRunning}
          <span class="hint"
            >{transfer.blocks}
            {transfer.blocks === 1 ? "block" : "blocks"}, {transfer.retries}
            {transfer.retries === 1 ? "retry" : "retries"}; typing waits</span
          >
          {#if transferShare !== null}
            <progress max="1" value={transferShare}></progress>
          {/if}
          <button data-transfer-cancel onclick={stopTransfer}>Cancel</button>
        {:else}
          <button
            data-transfer-dismiss
            onclick={() => {
              transfer = null;
              xterm?.focus();
            }}>Dismiss</button
          >
        {/if}
      </div>
    {/if}
    {#if logFailure}
      <div class="log-failed" role="alert" data-log-failed>
        <span class="reason">{logFailure}.</span>
        <button
          data-log-failed-dismiss
          onclick={() => {
            logFailure = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if backup?.kind === "asking"}
      <LoginBackupCheck
        question={backup.question}
        ondecide={(decision) => {
          session?.decideLoginBackup(decision);
          xterm?.focus();
        }}
      />
    {/if}
    {#if moveEnded}
      <div class="backup-failed" role="status" data-move-ended>
        <span class="reason">{moveEnded}</span>
        <button
          data-move-ended-dismiss
          onclick={() => {
            moveEnded = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if backupNotKept}
      <div class="backup-failed" role="status" data-login-backup-not-kept>
        <span class="reason"
          >The backup on login runs this once, but {backupNotKept}.</span
        >
        <button
          data-login-backup-not-kept-dismiss
          onclick={() => {
            backupNotKept = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if gitStoreFailed}
      <div class="backup-failed" role="status" data-login-backup-git-failed>
        <span class="reason"
          >The git store was not updated: {gitStoreFailed}</span
        >
        <button
          data-login-backup-git-dismiss
          onclick={() => {
            gitStoreFailed = null;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if backup?.kind === "failed" && !backupNoticeDismissed}
      <div class="backup-failed" role="status" data-login-backup-failed>
        <span class="reason">The backup on login failed: {backup.reason}.</span>
        <button
          data-login-backup-dismiss
          onclick={() => {
            backupNoticeDismissed = true;
            xterm?.focus();
          }}
        >
          Dismiss
        </button>
      </div>
    {/if}
    {#if closedCard}
      <!-- The card over the terminal says it and offers a way on. -->
    {:else if status.state === "closed" && session}
      <div class="ended" role="alert" data-session-ended>
        <span class="reason">{status.reason}.</span>
        {#if status.advice}
          <!-- What to change (#116); Enter then uses it (#130). -->
          <span data-session-advice>{status.advice}</span>
        {/if}
        {#if retry}
          <span data-auto-reconnect>
            Reconnecting in {retry.seconds} s (try {retry.attempt} of {retry.of}).
            Press any key to stop.
          </span>
        {:else if status.gaveUp}
          <span data-auto-reconnect-gave-up
            >Gave up reconnecting by itself.</span
          >
        {/if}
        <span>Press <kbd>Enter</kbd> to reconnect.</span>
        <button
          data-session-reconnect
          title="Log in again in this tab (Enter in the terminal)"
          onclick={() => {
            reconnectByHand();
            xterm?.focus();
          }}>Reconnect</button
        >
        <button data-session-new-connection onclick={ondismiss}
          >New connection</button
        >
      </div>
    {:else if status.state === "closed"}
      <!-- It never opened, so there is nothing to reconnect. -->
      <div class="ended" role="alert" data-session-failed>
        <span class="reason">{status.reason}.</span>
        {#if status.advice}
          <span data-session-advice>{status.advice}</span>
        {/if}
        <button data-session-new-connection onclick={ondismiss}
          >New connection</button
        >
      </div>
    {/if}
    {#if ticketQuestion}
      <LogTicketQuestion
        onanswer={(ticket) => ticketQuestion?.answer(ticket)}
      />
    {/if}
    {#if agentQuestion}
      {#key agentQuestion.key}
        {@const asked = agentQuestion.question}
        <AgentForwardingCheck
          question={asked}
          ready={session !== null}
          ondecide={(decision) => decideAgentForwarding(asked, decision)}
        />
      {/key}
    {/if}
    {#if x11Question}
      {#key x11Question.key}
        {@const asked = x11Question.question}
        <X11ForwardingCheck
          question={asked}
          ready={session !== null}
          ondecide={(decision) => decideX11Forwarding(asked, decision)}
        />
      {/key}
    {/if}
    {#if remoteQuestion}
      {#key remoteQuestion.key}
        {@const asked = remoteQuestion.question}
        <RemoteForwardCheck
          question={asked}
          ready={session !== null}
          ondecide={(decision) => decideRemoteForward(asked, decision)}
        />
      {/key}
    {/if}
    {#if vaultQuestion}
      <VaultUnlockCard
        reason={`${vaultQuestion}. Type the master password to reconnect.`}
        onunlocked={() => {
          vaultQuestion = null;
          reconnect();
        }}
        oncancel={() => {
          vaultQuestion = null;
          xterm?.focus();
        }}
      />
    {/if}
    {#if addressQuestion}
      {@const asked = addressQuestion}
      <AddressCheck
        changes={asked.changes}
        ongo={() => confirmAddress(asked)}
        onstop={() => {
          addressQuestion = null;
          xterm?.focus();
        }}
      />
    {/if}
    {#if hostKey}
      {#key hostKey.key}
        <HostKeyCheck
          question={hostKey.question}
          {workspace}
          ready={session !== null}
          ondecide={decideHostKey}
        />
      {/key}
    {/if}
    {#if prompt}
      {#key prompt.key}
        <LoginQuestions
          prompt={prompt.prompt}
          ready={session !== null}
          banner={bannerShown}
          onanswer={answer}
          oncancel={cancelLogin}
        />
      {/key}
    {/if}
    {#if pasteQuestion}
      <PasteConfirm
        text={pasteQuestion.text}
        lineCount={pasteQuestion.lineCount}
        target={name}
        environment={pasteQuestion.environment}
        lineDelayMs={pasteQuestion.lineDelayMs}
        controls={pasteQuestion.controls}
        controlLines={pasteQuestion.controlLines}
        controlLineCount={pasteQuestion.controlLineCount}
        markerRemoved={pasteQuestion.markerRemoved}
        guarded={pasteQuestion.guarded}
        onsend={() => answerPaste(true)}
        oncancel={() => answerPaste(false)}
      />
    {/if}
    {#if transferAsk && status.state === "connected"}
      <ModemTransfer
        direction={transferAsk}
        target={name}
        protocols={transferProtocols}
        initial={transferProtocol}
        onstart={beginTransfer}
        oncancel={() => {
          transferAsk = null;
          xterm?.focus();
        }}
      />
    {/if}
    {#if breakQuestion && status.state === "connected"}
      {@const asked = breakQuestion}
      {#key asked}
        <BreakCheck
          question={asked}
          target={name}
          onsend={(always) => answerBreak({ digest: asked.digest, always })}
          oncancel={() => answerBreak()}
        />
      {/key}
    {/if}
    {#if stepsQuestion}
      <StepsConfirm
        snippet={stepsQuestion.snippet}
        preview={stepsQuestion.preview}
        count={stepsQuestion.count}
        target={name}
        environment={stepsQuestion.environment}
        guarded={stepsQuestion.guarded}
        onrun={() => answerSteps(true)}
        oncancel={() => answerSteps(false)}
      />
    {/if}
    {#if status.state === "closed" && status.negotiation}
      <NegotiationFailure
        failure={status.negotiation}
        {ondismiss}
        {onsystemssh}
      />
    {/if}
    {#if status.state === "closed" && status.offersPasswordLogin && onpasswordlogin}
      {@const reason = status.reason}
      <!-- Below the device's login banner, if it sent one (#134). -->
      <div class="overlay" class:below-banner={bannerShown}>
        <form
          class="card"
          role="alert"
          data-password-fallback
          onsubmit={(event) => {
            event.preventDefault();
            onpasswordlogin?.(reason);
          }}
        >
          <h2>Could not log in with the key</h2>
          <p>{reason}.</p>
          {#if status.advice}
            <p data-session-advice>{status.advice}</p>
          {/if}
          <div class="actions">
            <button type="button" onclick={ondismiss}>Cancel</button>
            <button type="submit">Log in with a password</button>
          </div>
        </form>
      </div>
    {/if}
  </div>
  {#if safety.environment}
    <span
      class="env-line {safety.environment}"
      class:over={status.state === "closed"}
      data-session-line={safety.environment}
      aria-hidden="true"
    ></span>
  {/if}
</div>

<style>
  .session {
    height: 100%;
    display: grid;
    grid-template-rows: auto 1fr;
    grid-template-columns: minmax(0, 1fr);
    position: relative;
  }

  .session[data-environment="lab"] {
    --env-color: var(--env-lab);
  }

  .session[data-environment="staging"] {
    --env-color: var(--env-staging);
  }

  .session[data-environment="production"] {
    --env-color: var(--env-production);
  }

  .session[data-environment="production"] header {
    background: var(--env-production-bg);
  }

  .overlay {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
    overflow: auto;
  }

  /* The login banner stays readable above the card, and the terminal
     behind scrolls (#134). */
  .overlay.below-banner {
    align-items: end;
    background: transparent;
    pointer-events: none;
  }

  .overlay.below-banner > * {
    pointer-events: auto;
  }

  .card {
    width: min(22rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  .card h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  .card p {
    margin: 0;
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .card p::first-letter {
    text-transform: uppercase;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  /* One quiet line, whatever markers it shows: they never wrap it. */
  header {
    box-sizing: border-box;
    height: 30px;
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-1) 0 var(--space-3);
    overflow: hidden;
    background: var(--surface-raised);
    font-size: var(--text-xs);
    white-space: nowrap;
  }

  /* A multi-send member: a line under the header (no extra height). */
  .session.grouped header {
    box-shadow: inset 0 -2px var(--multi-send);
  }

  .role {
    flex: none;
    display: inline-flex;
    align-items: center;
    color: var(--muted);
    font-size: var(--text-md);
  }

  /* The user goes whole, before a letter of the name does: with no room for
     both, the device wraps to a second line, and only the last line shows. */
  .title {
    flex: 0 1 auto;
    display: flex;
    flex-wrap: wrap;
    align-content: flex-end;
    min-width: 3rem;
    height: 18px;
    overflow: hidden;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    line-height: 18px;
    font-weight: var(--weight-bold);
    color: var(--text);
  }

  .user {
    font-weight: normal;
    color: var(--muted);
    white-space: nowrap;
  }

  /* The margin forgives a rounded pixel. */
  .device {
    max-width: 100%;
    margin-right: -1px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* The device's name gives way last: this box gets narrower first, and a
     part with no room left wraps to a second line, out of sight. */
  .extras {
    /* So much more than the name that the name's share is no part of a
       pixel: that alone would cut it with an ellipsis. */
    flex: 0 1000000 auto;
    min-width: 0;
    height: 18px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: var(--space-2);
    overflow: hidden;
    line-height: 18px;
  }

  /* So that the first part can wrap too. */
  .extras::before {
    content: "";
    width: 0;
    height: 18px;
    margin-right: calc(-1 * var(--space-2));
  }

  .detail {
    flex: none;
    font-family: var(--font-mono);
  }

  .detail,
  .protocol {
    color: var(--muted);
  }

  .protocol {
    flex: none;
  }

  /* What is worth knowing of this session, in words: no boxes, but for
     production and the multi-send group. */
  .marker {
    flex: none;
    line-height: 18px;
    font-weight: var(--weight-medium);
    cursor: help;
  }

  .marker.recording {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--danger);
  }

  .recording-dot {
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
    background: var(--danger-fill);
  }

  .record-action {
    padding: 0 var(--space-1);
    border: none;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }

  .record-action:hover:not(:disabled) {
    background: var(--selected);
  }

  .environment {
    color: var(--env-color);
  }

  .environment.production {
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-sm);
    color: var(--on-env-production);
    background: var(--env-production);
    font-weight: var(--weight-bold);
  }

  .forwarded,
  .unencrypted {
    color: var(--danger);
  }

  .legacy,
  .log-off,
  .backup.asking,
  .backup.failed {
    color: var(--warning);
  }

  .multi-send {
    padding: 0 var(--space-1-5);
    border: 1px solid var(--multi-send);
    border-radius: var(--radius-sm);
    background: var(--multi-send-bg);
    color: var(--text);
    font-weight: var(--weight-semibold);
  }

  .multi-send .not-receiving {
    color: var(--warning);
  }

  .backup,
  .answered {
    color: var(--muted);
  }

  .backup-failed {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--border);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .backup-failed .reason {
    flex: 1 1 14rem;
    overflow-wrap: anywhere;
  }

  .status {
    /* Takes the room left; cut short before anything else is. */
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--muted);
    text-align: right;
  }

  /* Connected is what is expected: the tab's mark says it. */
  .status.quiet {
    position: relative;
  }

  .tool {
    flex: none;
    min-height: 0;
    height: var(--control-height-small);
    padding: 0 var(--space-2);
    border-color: transparent;
    background: none;
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .tool:hover {
    color: var(--text);
    background: var(--selected);
  }

  .status .state-mark {
    display: inline-block;
    margin-right: var(--space-1-5);
  }

  .menu-button {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: var(--control-height-small);
    height: var(--control-height-small);
    min-height: 0;
    padding: 0;
    border-color: transparent;
    background: none;
    color: var(--muted);
  }

  .menu-button:hover,
  .menu-button[aria-expanded="true"] {
    color: var(--text);
    background: var(--selected);
  }

  .body {
    position: relative;
    min-height: 0;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
  }

  /* The multi-send frame (#117): dashed, in the multi-send colour, inside
     the environment's line and production's red frame (`PaneView`): both
     show together. It takes no clicks. */
  .group-frame {
    position: absolute;
    inset: 0 var(--env-line-width) var(--env-line-width);
    z-index: 2;
    pointer-events: none;
    border: 2px dashed var(--multi-send);
  }

  /* Said inside the frame of the terminal being typed in, at the top, over
     the terminal's first line only as wide as its text. */
  .group-warning {
    position: absolute;
    top: 0;
    right: var(--space-2);
    z-index: 3;
    max-width: calc(100% - var(--space-4));
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--on-env-production);
    background: var(--env-production);
    border-radius: 0 0 var(--radius-md) var(--radius-md);
    pointer-events: none;
  }

  .ended {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--danger-fill);
    font-size: var(--text-sm);
  }

  .steps-run {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--accent);
    font-size: var(--text-sm);
  }

  .steps-run.failed {
    border-top-color: var(--warning);
  }

  .transfer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--accent);
    font-size: var(--text-sm);
  }

  .transfer.failed {
    border-top-color: var(--warning);
  }

  .transfer .reason {
    flex: 1 1 14rem;
    overflow-wrap: anywhere;
  }

  .transfer .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .transfer progress {
    flex: 0 1 8rem;
    accent-color: var(--accent);
  }

  .transfer button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .steps-run .reason {
    flex: 1 1 14rem;
    overflow-wrap: anywhere;
  }

  .steps-run .answered,
  .steps-run .hint {
    color: var(--muted);
  }

  .steps-run .hint {
    font-size: var(--text-xs);
  }

  .log-failed {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--warning);
    color: var(--warning);
    font-size: var(--text-sm);
  }

  .log-failed .reason {
    flex: 1 1 14rem;
    overflow-wrap: anywhere;
  }

  .ended .reason {
    flex: 1 1 14rem;
  }

  .ended button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .log-failed button,
  .backup-failed button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .log-failed .reason::first-letter,
  .ended .reason::first-letter {
    text-transform: uppercase;
  }

  .search {
    position: absolute;
    top: 0.4rem;
    right: 1.2rem;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    max-width: calc(100% - 2rem);
    padding: var(--space-1) var(--space-1-5);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-small);
    font-size: var(--text-xs);
  }

  .search input[name="search"] {
    width: 12rem;
    min-width: 4rem;
    flex: 1 1 auto;
  }

  .search .results {
    min-width: 4.5rem;
    color: var(--muted);
    white-space: nowrap;
  }

  .search label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-0-5);
    white-space: nowrap;
    font-family: var(--font-mono);
  }

  .search button {
    min-width: var(--control-height-small);
    padding: 0 var(--space-1-5);
  }

  .terminal {
    /* xterm's fit addon reads this element's height and width without its
       padding, or the last line is cut off. */
    box-sizing: content-box;
    min-height: 0;
    min-width: 0;
    /* Room for the environment's line, and for the frame the pane may get:
       always there, so that neither changes the terminal's size. */
    padding: var(--space-1) var(--env-line-width) var(--env-line-width)
      var(--space-2-5);
    background: var(--terminal);
    /* Not `hidden`: the browser may still scroll that, to reach xterm's
       hidden text field. */
    overflow: clip;
    /* xterm's layers carry z-indexes (the WebGL addon's canvases, inline);
       kept inside the terminal, so that the questions drawn over it get
       the clicks. */
    isolation: isolate;
  }
</style>
