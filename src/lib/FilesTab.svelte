<script lang="ts">
  // A host's files over SFTP, in its tab (#103; one tab per host, main
  // window only). It connects when it opens, with the host's stored profile
  // or a login typed here; host-key and login questions are asked over the
  // tab with the terminal's components. It lists one folder at a time and
  // renames, deletes and makes folders on the device; on a production host
  // each of those asks first, Cancel focused.
  //
  // Transfers (#106): Upload (a file dialog, or files dropped on the tab)
  // into the folder shown, Download of the selected files into a folder
  // picked (remembered for the next one). An upload asks first on a
  // production host (Cancel focused) and over files of the same name; a
  // download asks over local files of the same name. The transfer list
  // shows each one, waiting ones in order, finished ones kept while the tab
  // is open. A device without SFTP gets a form that sends and fetches by
  // path over SCP. The connection and the transfers end with the tab.
  //
  // The Local pane (#167) shows a folder of this computer beside the device's:
  // its ticked files upload into the device's folder, and Download puts the
  // device's selection into the pane's folder; both ask what the tab's own
  // transfers ask.
  //
  // A name pulled out of the window (#167) drags the file, the ticked files or
  // the folder to the desktop or another program (`dragOut.ts`): where the
  // system says which folder they were dropped in, that is a download into it
  // like any other; on Windows the program asks for the files itself, and their
  // transfers are listed here all the same.
  //
  // Edit (#167) on a file opens it in a text editor in place of the panes
  // (`FileEditor`), and over SCP a path typed in the fetch form does; the
  // core reads and writes it through the transfer engine.
  //
  // Permissions… on an entry (#167) shows its mode and sets a new one over
  // SFTP (`PermissionsDialog`); over SCP the tab says it cannot. Keep file
  // times (on) gives each finished transfer its source's modification time.
  //
  // Over SCP each transfer logs in again (#109): what that login asks (a
  // one-time code, a host key trusted once) comes as the browser's events
  // and is asked over the tab with the same components; Cancel fails that
  // transfer alone.
  //
  // A login typed here is kept by the core, not the page, to connect again
  // (#453): it goes to a new address only once the terminal's address card
  // is answered, and is typed again once a device refused it. The folder
  // shown and a file being edited stay through both questions.
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import ArrowDown from "@lucide/svelte/icons/arrow-down";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import FolderSync from "@lucide/svelte/icons/folder-sync";
  import Download from "@lucide/svelte/icons/download";
  import FileIcon from "@lucide/svelte/icons/file";
  import Folder from "@lucide/svelte/icons/folder";
  import FolderUp from "@lucide/svelte/icons/folder-up";
  import LockKeyhole from "@lucide/svelte/icons/lock-keyhole";
  import TextCursorInput from "@lucide/svelte/icons/text-cursor-input";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import FolderPlus from "@lucide/svelte/icons/folder-plus";
  import Link from "@lucide/svelte/icons/link";
  import Pencil from "@lucide/svelte/icons/pencil";
  import PanelLeft from "@lucide/svelte/icons/panel-left";
  import RefreshCw from "@lucide/svelte/icons/refresh-cw";
  import Upload from "@lucide/svelte/icons/upload";
  import AddressCheck from "./AddressCheck.svelte";
  import SyncDialog from "./SyncDialog.svelte";
  import CopyButton from "./CopyButton.svelte";
  import HostKeyCheck from "./HostKeyCheck.svelte";
  import LoginQuestions from "./LoginQuestions.svelte";
  import type { AddressChange, AddressChanges } from "./credentials";
  import {
    acceptForTab,
    loginForm,
    loginToType,
    typedLogin,
    type TypedLogin,
  } from "./tabLogin";
  import {
    filesTabKey,
    setActiveTransfers,
    setUnsavedEdit,
  } from "./fileTransfers.svelte";
  import {
    canDragOut,
    dragOut,
    onPull,
    stopDragOut,
    type Dragged,
    type DragNews,
  } from "./dragOut";
  import DirList from "./DirList.svelte";
  import FileEditor from "./FileEditor.svelte";
  import FreeSpace from "./FreeSpace.svelte";
  import PermissionsDialog from "./PermissionsDialog.svelte";
  import LocalPane from "./LocalPane.svelte";
  import NotEnoughSpace from "./NotEnoughSpace.svelte";
  import { giveToView, keysNow } from "./keys";
  import { anyOver, focusUncovered, overTab } from "./overWindow";
  import TransferVerification from "./TransferVerification.svelte";
  import VaultUnlockCard from "./VaultUnlockCard.svelte";
  import WaitsFor from "./WaitsFor.svelte";
  import { saidToo } from "./notices";
  import { profiles } from "./profiles.svelte";
  import { wheelSideways } from "./sideways";
  import { onVaultChanged } from "./vault";
  import {
    answerFiles,
    baseName,
    cancelFiles,
    cancelFolder,
    cancelTransfer,
    checkResume,
    closeFiles,
    closeFilesHost,
    decideFilesHostKey,
    deleteFile,
    downloadFiles,
    existingLocally,
    fetchFile,
    joinPath,
    listFiles,
    makeFolder,
    openFiles,
    presentFiles,
    renameFile,
    setKeepTimes,
    setKeepTimesScp,
    setParallel,
    getParallel,
    PARALLEL_DEFAULT,
    PARALLEL_MAX,
    type Permissions,
    resumeTransfer,
    sendFile,
    sendFileInPlace,
    sendFileAnyway,
    resumeTransferAnyway,
    folderSpace,
    discardFolderPlan,
    folderSummary,
    planDownloadFolder,
    planUploadFolder,
    startFolder,
    startSync,
    sizeText,
    timeText,
    uploadFiles,
    type Added,
    type BrowserEvent,
    type Dir,
    type FolderPlan,
    type FolderStarted,
    type SyncPlan,
    type Skipped,
    type Listing,
    type RemoteEntry,
    type Space,
    type TransferState,
    type TransferUpdate,
  } from "./files";
  import {
    ended as folderEnded,
    finish as finishFolder,
    left as folderLeft,
    newFolderRun,
    noteStarted,
    noteState,
    running as folderRunning,
    type FolderRun,
  } from "./folderRun";
  import { hostSafety, inventory, workspaceHere } from "./inventory.svelte";
  import {
    reconnectFailure,
    type HostKeyDecision,
    type HostKeyQuestion,
    type LoginPrompt,
  } from "./session";
  import { findHost, resolveSettings } from "./workspace";

  interface Props {
    /** The host whose files are shown. */
    host: string;
  }

  let { host }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const name = $derived(
    (inventory.workspace && findHost(inventory.workspace.tree, host)?.name) ??
      host,
  );
  const production = $derived(hostSafety(host)?.environment === "production");

  type Phase =
    | { kind: "starting" }
    /** The host has no stored profile: a login is typed here. */
    | { kind: "credentials"; why: string | null }
    | { kind: "connecting" }
    | { kind: "connected" }
    /** No SFTP: transfers by path over SCP, no connection held. */
    | {
        kind: "transferOnly";
        reason: string;
        hint: string | null;
        folder: string | null;
        lists: boolean;
      }
    | { kind: "failed"; reason: string }
    | { kind: "lost"; reason: string };

  let phase = $state<Phase>({ kind: "starting" });
  /** The open browser's id, once the shell has given it. */
  let browser = $state<number | null>(null);
  /** Counts browsers opened, so a closed one's late events are dropped. */
  let generation = 0;
  /** What the browser `from` says while the shell is asked for the next one:
   * shown if it stays, as when a new address must be confirmed first. */
  let held: { from: number; events: BrowserEvent[] } | null = null;
  /** The core keeps the login typed for the last browser, to connect
   * again without asking. */
  let kept = false;
  /** The username typed last, filled in when the login is asked again. */
  let username = $state("");
  /** The folder the next browser starts in, while its login is asked. */
  let startIn: string | null = null;
  /** The vault is locked (#96): a new login waits for the master password. */
  const vaultLocked = $derived(profiles.vault === "locked");
  /** The master password is asked, to connect again. */
  let unlocking = $state(false);
  /** The last browser the shell gave, whose transfers end with the tab: by
   * it the core knows whose tab closes though the host's id went to another
   * host (#463). Null: there is nothing to close. */
  let latest: number | null = null;
  /** What this tab's transfers and unsaved text are counted under. */
  const counts = filesTabKey();
  /** The file open in the editor has changes that are not saved. */
  let unsaved = $state(false);

  let hostKey = $state<{ question: HostKeyQuestion; key: number } | null>(null);
  let prompt = $state<{ prompt: LoginPrompt; key: number } | null>(null);
  /** The kept login would go to a new address: asked first (#93). */
  let moved = $state<AddressChanges | null>(null);
  let questions = 0;

  let listing = $state<Listing | null>(null);
  /** The free space of the folder shown (#167); null is unknown, undefined
   * is not asked yet (a new folder, or the connection is lost). */
  let space = $state<Space | null | undefined>(undefined);
  let path = $state("");
  let notice = $state<string | null>(null);
  /** What the login waits for (a touch of the security key, #124). */
  let waitsFor = $state<string | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** The files of the listing chosen for Download, by name. */
  let selected = $state<string[]>([]);
  /** The entry whose permissions are being looked at (#167). */
  let permissioning = $state<RemoteEntry | null>(null);
  /** Transfers keep the files' modification time (#167): on as the tab
   * opens, and told to each browser it opens. */
  let keepTimes = $state(true);
  /** SCP sends the time too (`scp -p`): off unless chosen, since some
   * devices refuse the flag. */
  let keepTimesScp = $state(false);
  /** How many transfers to this host run at once (#167): 1 to 8, told to
   * each browser the tab opens. */
  let parallel = $state(PARALLEL_DEFAULT);
  /** What the user typed, sent to each browser the tab opens (even 3); the
   * box shows what the core says it runs, which a device that refused an
   * extra session may have lowered. */
  let chosenParallel = $state<number | null>(null);
  /** The path of the file open in the editor (#167), if one is. */
  let editing = $state<string | null>(null);

  /** A name being typed: for a new folder, or a rename of `entry`. */
  let naming = $state<{ entry: RemoteEntry | null; value: string } | null>(
    null,
  );
  /** A change on a production host, waiting for its answer. */
  let confirming = $state<{
    text: string;
    label: string;
    run: () => void;
  } | null>(null);
  /** A transfer's question (production, or files of the same name),
   * waiting for its answer. */
  let transferQuestion = $state<{
    kind: "upload" | "download";
    title: string;
    /** The names that would be replaced. */
    replaced: string[];
    /** Where they are. */
    where: string;
    label: string;
    run: () => void;
    /** More to say before the question's buttons. */
    detail?: string;
    /** Asked even with nothing to replace (a folder: its counts). */
    always?: boolean;
    /** What a folder leaves out, and why. */
    skipped?: Skipped[];
    /** How many were left out in all (`skipped` holds the first few). */
    skippedCount?: number;
    /** Hidden files and folders of a folder download, and how many. */
    hidden?: string[];
    hiddenCount?: number;
    /** A plan to drop when the answer is no. */
    plan?: number;
  } | null>(null);
  /** The last folder run (#165): one row for the whole folder, counted
   * while it runs and summarised by the core when it ends. Its files are
   * not listed one by one. */
  let folderResult = $state<FolderRun | null>(null);
  const FOLDER_SHOWN = 10;
  /** The rows drawn at first, and by each Show more: a device may list a
   * hundred thousand entries. */
  const ROWS_SHOWN = 5000;
  let rowsShown = $state(ROWS_SHOWN);
  /** Synchronise… is open (#165, part 2). */
  let syncing = $state(false);
  /** Where the keyboard starts once connected: the path of the folder shown,
   * or over SCP the file to send. */
  let pathInput = $state<HTMLInputElement>();
  let sendInput = $state<HTMLInputElement>();
  let nameInput = $state<HTMLInputElement>();
  let cancelButton = $state<HTMLButtonElement>();
  let transferCancel = $state<HTMLButtonElement>();
  let transferConfirm = $state<HTMLButtonElement>();
  let root = $state<HTMLDivElement>();

  /** One transfer in the list, with what its speed is worked out from. */
  interface Row {
    added: Added;
    state: TransferState;
    /** Bytes per second, smoothed; null until known. */
    speed: number | null;
    sample: { done: number; at: number } | null;
    /** Sent again with the overwrite in place allowed, or resumed. */
    retried?: boolean;
    /** Dragged to another program, which puts it where it was dropped. */
    handed?: boolean;
  }

  let transfers = $state<Row[]>([]);
  /** The rows by transfer id, so an update finds its row at once. */
  const rowById = new Map<number, Row>();
  /** States that arrived before their transfer was listed. */
  const early = new Map<number, TransferState>();
  /** The folder the last download went into. */
  let downloadFolder = $state<string | null>(null);
  /** This desktop lets files be dragged out of the window (#167). */
  let dragsOut = $state(false);
  /** A name is being dragged out. */
  let pulling = $state(false);
  /** The press on a name became a drag: a click that still comes of it opens
   * nothing. */
  let pulled = false;
  /** Files are being dragged over this tab. */
  let dragging = $state(false);
  /** The local pane is shown beside the device's listing (#167), and the
   * folder it shows: a download goes there, with no folder to pick. */
  let localOpen = $state(false);
  let localFolder = $state<string | null>(null);
  /** Counted up when a transfer ends, so the local pane lists again. */
  let localRefresh = $state(0);

  /** The SCP form's fields. */
  let sendLocal = $state("");
  let sendRemote = $state("");
  /** The path the form filled in, until typed over. */
  let filledRemote = "";
  let fetchRemote = $state("");
  let fetchInto = $state("");
  let fetchIntoInput = $state<HTMLInputElement>();
  /** The folder listed with `dir`, and what came of it (#689). */
  let dirPath = $state("");
  let dir = $state<Dir | null>(null);

  let unlistenDrops: (() => void) | null = null;
  let unlistenVault: (() => void) | null = null;
  let destroyed = false;
  let ticker: ReturnType<typeof setInterval> | undefined;

  onMount(() => {
    void start(null);
    void canDragOut()
      .then((can) => (dragsOut = can === true))
      .catch(() => {});
    // The core drops the login typed here at a lock.
    void onVaultChanged((status) => {
      if (status !== "locked") return;
      kept = false;
      moved = null;
    }).then((unlisten) => {
      if (destroyed) unlisten();
      else unlistenVault = unlisten;
    });
    // A transfer that moves no byte sends no state: its speed falls here.
    ticker = setInterval(() => {
      for (const row of transfers)
        if (row.state.kind === "running") sample(row, row.state.done);
    }, 1000);
    void getCurrentWebview()
      .onDragDropEvent((event) => ondrag(event.payload))
      .then((unlisten) => {
        if (destroyed) unlisten();
        else unlistenDrops = unlisten;
      });
  });
  onDestroy(() => {
    destroyed = true;
    clearInterval(ticker);
    unlistenDrops?.();
    unlistenVault?.();
    generation += 1;
    // Closes the browsers too, once a cancelled upload removed its partial
    // file over their connection. One still being opened closes when its id
    // comes.
    if (latest !== null) void closeFilesHost(host, latest);
  });

  const isActive = (state: TransferState) =>
    state.kind === "waiting" ||
    state.kind === "connecting" ||
    state.kind === "running" ||
    state.kind === "verifying";

  // The app asks before closing the tab, the window or the workspace
  // while any of these run or wait.
  $effect(() => {
    setActiveTransfers(
      host,
      transfers.filter((row) => isActive(row.state)).length +
        (folderResult && folderRunning(folderResult)
          ? Math.max(1, folderLeft(folderResult))
          : 0),
      counts,
    );
    return () => setActiveTransfers(host, 0, counts);
  });
  $effect(() => {
    setUnsavedEdit(host, unsaved, counts);
    return () => setUnsavedEdit(host, false, counts);
  });

  const RAW_FILES_REASON =
    "This host is reached over raw TCP, and files go over SSH (SFTP or SCP): " +
    "a raw port does not speak it. Set the host's protocol to SSH, with its SSH port, to use files.";

  /** Connects as the host logs in, starting in `folder` (else where the
   * host's platform puts files); with the login typed before, while the
   * core keeps it. */
  async function start(folder: string | null) {
    startIn = folder;
    if (kept) return open(null, folder);
    // The tab closed meanwhile connects to nothing.
    const mine = generation;
    phase = { kind: "starting" };
    // A raw TCP port speaks neither SFTP nor SCP (#133): say so at once,
    // rather than ask for a login that cannot be used.
    try {
      const { protocol } = await resolveSettings(workspace, {
        kind: "host",
        id: host,
      });
      if (mine !== generation) return;
      if (protocol.value === "raw") {
        phase = { kind: "failed", reason: RAW_FILES_REASON };
        return;
      }
    } catch {
      // The connection says more if the host is unusable.
    }
    let asked;
    try {
      asked = await loginToType(workspace, host);
    } catch (reason) {
      if (mine === generation)
        phase = { kind: "failed", reason: String(reason) };
      return;
    }
    if (mine !== generation) return;
    if (asked) phase = { kind: "credentials", why: asked.why };
    else void open(null, folder);
  }

  /** Opens a new browser in place of the last one, if there was one,
   * starting in `folder`. The host's waiting transfers go on through it. */
  async function open(
    credentials: TypedLogin | null,
    folder: string | null,
    confirmed: AddressChange[] = [],
  ) {
    const before = browser;
    const was = { generation, phase, hostKey, prompt, notice, waitsFor };
    const meanwhile: BrowserEvent[] = [];
    held = { from: generation, events: meanwhile };
    browser = null;
    generation += 1;
    const mine = generation;
    hostKey = null;
    prompt = null;
    moved = null;
    naming = null;
    permissioning = null;
    confirming = null;
    transferQuestion = null;
    error = null;
    notice = null;
    waitsFor = null;
    phase = { kind: "connecting" };
    try {
      const id = await openFiles(
        workspace,
        host,
        credentials,
        folder,
        before,
        confirmed,
        (event) => {
          if (mine === generation) onevent(event);
          else if (mine === held?.from) held.events.push(event);
        },
      );
      if (mine === generation) {
        held = null;
        browser = id;
        latest = id;
        if (!keepTimes) void setKeepTimes(id, false);
        if (keepTimesScp) void setKeepTimesScp(id, true);
      } else void closeFiles(id);
    } catch (error) {
      if (mine !== generation) return;
      // The last browser was not replaced: over SCP its transfers still
      // ask through the tab.
      held = null;
      browser = before;
      ({ generation, phase, hostKey, prompt, notice, waitsFor } = was);
      const { reason, confirm } = reconnectFailure(error);
      // Asked over the tab as it was, the file being edited included.
      moved = confirm;
      for (const event of meanwhile) onevent(event);
      if (!confirm) {
        kept = false;
        phase = { kind: "failed", reason };
      }
    }
  }

  function logIn(answers: string[]) {
    const login = typedLogin(answers);
    username = login.username;
    void open(login, startIn);
  }

  /** The user said yes to the new addresses `asked`: connects there with
   * the login typed before. */
  async function confirmAddress(asked: AddressChanges) {
    const mine = generation;
    moved = null;
    try {
      await acceptForTab(workspace, asked);
      if (mine === generation) void open(null, startIn, asked.changes);
    } catch (reason) {
      if (mine === generation)
        error = `The new address could not be kept: ${reason}`;
    }
  }

  function onevent(event: BrowserEvent) {
    switch (event.kind) {
      case "hostKey":
        hostKey = { question: event.question, key: ++questions };
        break;
      case "prompt":
        prompt = { prompt: event.prompt, key: ++questions };
        break;
      case "notice":
        notice =
          phase.kind === "connecting"
            ? saidToo(notice, event.text)
            : event.text;
        // The device may have lowered how many run at once.
        if (browser !== null) void readParallel(browser);
        break;
      case "waiting":
        waitsFor = event.text;
        break;
      case "connected":
        kept = event.kept;
        show(event.listing);
        // What the login said stays beside why the folder is not the one
        // asked for.
        notice =
          [notice, event.notice].filter((said) => said).join("; ") || null;
        phase = { kind: "connected" };
        void tick().then(() => giveToView(pathInput));
        break;
      case "transferOnly":
        kept = event.kept;
        if (!fetchInto && downloadFolder) fetchInto = downloadFolder;
        // The send's path starts as the platform's file folder (a chosen
        // file adds its name); a path typed by hand stays.
        if (
          event.folder &&
          (!sendRemote.trim() || sendRemote === filledRemote)
        ) {
          sendRemote = joinPath(event.folder, "");
          filledRemote = sendRemote;
        }
        phase = {
          kind: "transferOnly",
          reason: event.reason,
          hint: event.hint,
          folder: event.folder,
          lists: event.lists,
        };
        // What another connection listed may be out of date.
        dir = null;
        if (!dirPath) dirPath = event.folder ?? "flash:";
        void tick().then(() => giveToView(sendInput));
        break;
      case "failed":
        kept = event.kept;
        hostKey = null;
        prompt = null;
        waitsFor = null;
        phase = { kind: "failed", reason: event.reason };
        break;
      case "lost":
        kept = event.kept;
        // Nothing is left to send to a new address.
        if (!kept) moved = null;
        naming = null;
        confirming = null;
        transferQuestion = null;
        space = undefined;
        phase = { kind: "lost", reason: event.reason };
        break;
      case "questionClosed":
        hostKey = null;
        prompt = null;
        break;
    }
  }

  /** The core's number of transfers at once, shown in the box. */
  async function readParallel(id: number) {
    try {
      const now = await getParallel(id);
      if (typeof now === "number" && browser === id) parallel = now;
    } catch {
      // The box keeps what it shows.
    }
  }

  // Once a browser is connected (its protocol known): send the choice, if
  // there is one, and show what the core runs.
  $effect(() => {
    const id = browser;
    const kind = phase.kind;
    if (id === null || (kind !== "connected" && kind !== "transferOnly"))
      return;
    const chosen = untrack(() => chosenParallel);
    void (async () => {
      if (chosen !== null) {
        try {
          await setParallel(id, chosen);
        } catch {
          // The core keeps its own number.
        }
      }
      await readParallel(id);
    })();
  });

  function show(next: Listing) {
    if (next.folder !== listing?.folder) {
      selected = [];
      space = undefined;
      rowsShown = ROWS_SHOWN;
    } else
      selected = selected.filter((name) =>
        next.entries.some((entry) => entry.name === name),
      );
    listing = next;
    path = next.folder;
    void refreshSpace(next.folder);
  }

  /** Asks the free space of `folder`, after each listing (so after every
   * transfer too): what the device says, else unknown (#167). */
  async function refreshSpace(folder: string) {
    const id = browser;
    if (id === null) return;
    let answer: Space | null = null;
    try {
      answer = await folderSpace(id, folder);
    } catch {
      // Unknown: the listing already says what is wrong.
    }
    if (browser === id && listing?.folder === folder) space = answer;
  }

  function reconnect() {
    void start(listing?.folder ?? null);
  }

  /** The vault is unlocked again: connects as before. */
  function unlocked() {
    unlocking = false;
    reconnect();
  }

  function decide(decision: HostKeyDecision) {
    if (browser !== null && hostKey)
      void decideFilesHostKey(browser, hostKey.question.id, decision);
    hostKey = null;
  }

  function answer(answers: string[]) {
    if (browser !== null && prompt)
      void answerFiles(browser, prompt.prompt.id, answers);
    prompt = null;
  }

  function cancelPrompt() {
    if (browser !== null) void cancelFiles(browser);
    prompt = null;
  }

  /** Runs `action` (one at a time), showing its failure; a new listing it
   * gives is shown. */
  async function attempt(action: () => Promise<Listing>) {
    if (busy || browser === null) return;
    busy = true;
    error = null;
    try {
      show(await action());
      notice = null;
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
      void tick().then(keysAfter);
    }
  }

  /** The buttons were off while an action ran, so that the one its form was
   * opened with could not have the keyboard back; its row may be gone. */
  function keysAfter() {
    const slot = pathInput?.closest<HTMLElement>(".slot");
    if (anyOver() || (slot && !("viewActive" in slot.dataset))) return;
    keysNow().giveBack();
    giveToView(pathInput);
  }

  function go(to: string) {
    const id = browser;
    const from = listing?.folder ?? "";
    if (id !== null) void attempt(() => listFiles(id, from, to));
  }

  /** Lists the folder shown again after a transfer, leaving the path box
   * and the error as they are. */
  async function refreshListing() {
    const id = browser;
    const folder = listing?.folder;
    if (phase.kind !== "connected" || id === null || folder === undefined)
      return;
    try {
      const next = await listFiles(id, folder, "");
      if (browser === id && listing?.folder === folder) {
        const typedPath = path;
        show(next);
        path = typedPath;
      }
    } catch {
      // The next action says what is wrong.
    }
  }

  /** Runs `run` at once, or on a production host once confirmed. */
  function asking(text: string, label: string, run: () => void) {
    if (!production) return run();
    confirming = { text, label, run };
    void tick().then(() => cancelButton?.focus());
  }

  function startNaming(entry: RemoteEntry | null) {
    error = null;
    naming = { entry, value: entry?.name ?? "" };
    void tick().then(() => {
      nameInput?.focus();
      nameInput?.select();
    });
  }

  function submitName() {
    const current = naming;
    const id = browser;
    const folder = listing?.folder;
    if (!current || id === null || folder === undefined) return;
    naming = null;
    const value = current.value;
    const entry = current.entry;
    if (entry)
      asking(
        `Rename ${entry.name} to ${value.trim()} on ${name}?`,
        "Rename",
        () => void attempt(() => renameFile(id, folder, entry.name, value)),
      );
    else
      asking(
        `Make the folder ${value.trim()} on ${name}?`,
        "Make folder",
        () => void attempt(() => makeFolder(id, folder, value)),
      );
  }

  function remove(entry: RemoteEntry) {
    const id = browser;
    const folder = listing?.folder;
    if (id === null || folder === undefined) return;
    asking(
      `Delete ${entry.kind === "folder" ? `the folder ${entry.name}` : entry.name} on ${name}? It cannot be undone.`,
      "Delete",
      () => void attempt(() => deleteFile(id, folder, entry.name, entry.kind)),
    );
  }

  function escape(event: KeyboardEvent, close: () => void) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  }

  // ---- Transfers ----

  const filesText = (names: string[]) =>
    names.length === 1 ? names[0] : `${names.length} files`;

  /** Asks the transfer question (Cancel focused on production for an
   * upload), or runs `run` when there is nothing to ask. */
  function askTransfer(question: NonNullable<typeof transferQuestion>) {
    const ask =
      question.always ||
      question.replaced.length > 0 ||
      (question.kind === "upload" && production);
    if (!ask) return question.run();
    transferQuestion = question;
    void tick().then(() =>
      focusUncovered(
        question.kind === "upload" && production
          ? transferCancel
          : transferConfirm,
      ),
    );
  }

  function answerTransfer(go: boolean) {
    const question = transferQuestion;
    transferQuestion = null;
    if (go && question) question.run();
    else if (question?.plan !== undefined)
      void discardFolderPlan(question.plan);
  }

  const plural = (count: number, one: string, many = `${one}s`) =>
    `${count} ${count === 1 ? one : many}`;

  /** Asks about a folder planned by the core: its counts and total size
   * first, what is left out, then yes. */
  function askFolder(plan: FolderPlan) {
    const up = plan.direction === "upload";
    const short = plan.notEnoughSpace;
    const parts = [
      `${plural(plan.files, "file")} (${sizeText(plan.bytes)})`,
      plan.folders > 0 ? plural(plan.folders, "folder") : null,
    ].filter((part) => part !== null);
    let detail = `${parts.join(" in ")} will be ${up ? "uploaded" : "downloaded"}. Files of the same name are replaced.`;
    if (plan.note) detail += ` ${plan.note}.`;
    if (short)
      detail += ` The device says it has ${sizeText(short.free)} free, and the folder is ${sizeText(short.needed)}: it may not fit.`;
    const verb = up ? "Upload" : "Download";
    askTransfer({
      kind: plan.direction,
      title: `${verb} the folder ${plan.name} ${up ? "to" : "into"} ${plan.target}?`,
      replaced: [],
      where: "",
      label: short ? `${verb} anyway` : verb,
      detail,
      always: true,
      skipped: plan.skipped,
      skippedCount: plan.skippedCount,
      hidden: plan.hidden,
      hiddenCount: plan.hiddenCount,
      plan: plan.id,
      run: () => void runFolder(plan, short !== null),
    });
  }

  /** Starts a confirmed folder, then shows how it ended. The folder's
   * files do not become rows: one summary row counts them, and the listing
   * is read again a few seconds apart while it runs and once at the end,
   * not at every file. */
  async function runFolder(plan: FolderPlan, anyway: boolean) {
    await runStarted(plan.name, plan.files, plan.id, "folder", (update) =>
      startFolder(plan.id, anyway, update),
    );
  }

  /** Starts a confirmed synchronisation: the same row and summary as a
   * folder's, with the deletions only when they were said yes to. */
  async function runSync(
    plan: SyncPlan,
    anyway: boolean,
    del: boolean,
    clocks: boolean,
  ) {
    syncing = false;
    const total = plan.upCount + plan.downCount;
    await runStarted(
      plan.local.split(/[/\\]/).filter(Boolean).pop() ?? plan.local,
      total,
      plan.id,
      "sync",
      (update) => startSync(plan.id, anyway, del, clocks, update),
    );
  }

  async function runStarted(
    label: string,
    total: number,
    plan: number | null,
    kind: "folder" | "sync",
    start: (update: (each: TransferUpdate) => void) => Promise<FolderStarted>,
  ) {
    // One run at a time: its row is the one on screen.
    if (folderRunning(folderResult)) {
      if (plan !== null) void discardFolderPlan(plan);
      return;
    }
    error = null;
    const result: FolderRun = $state(newFolderRun(label, total, kind));
    folderResult = result;
    const names = new Map<number, string>();
    let refresh: ReturnType<typeof setTimeout> | null = null;
    const update = (each: TransferUpdate) => {
      if (!noteState(result, each.id, each.state, names)) return;
      refresh ??= setTimeout(() => {
        refresh = null;
        void refreshListing();
      }, 2000);
    };
    try {
      const started = await start(update);
      noteStarted(result, started, names);
      try {
        finishFolder(result, await folderSummary(started.run));
      } catch (reason) {
        // The row ends with what it counted; the reason is said too.
        error = String(reason);
        finishFolder(result, null);
      }
    } catch (reason) {
      error = String(reason);
      if (folderResult === result) folderResult = null;
    }
    if (refresh) clearTimeout(refresh);
    void refreshListing();
  }

  async function chooseUploadFolder() {
    const id = browser;
    const folder =
      phase.kind === "transferOnly" ? phase.folder : listing?.folder;
    if (id === null || !folder) return;
    const local = await chooseFolder(`Upload a folder to ${folder} on ${name}`);
    if (!local) return;
    error = null;
    try {
      askFolder(await planUploadFolder(id, folder, local));
    } catch (reason) {
      error = String(reason);
    }
  }

  async function chooseDownloadFolder(entry: RemoteEntry) {
    const id = browser;
    const folder = listing?.folder;
    if (id === null || folder === undefined) return;
    const into = await chooseFolder(`Download the folder ${entry.name} into`);
    if (into) await downloadFolderInto(id, folder, entry.name, into);
  }

  async function downloadFolderInto(
    id: number,
    folder: string,
    name: string,
    into: string,
  ) {
    downloadFolder = into;
    error = null;
    try {
      askFolder(await planDownloadFolder(id, folder, name, into));
    } catch (reason) {
      error = String(reason);
    }
  }

  /** Lists transfers the core added, applying states that came first. */
  function list(added: Added[], handed = false) {
    for (const each of added) {
      const state = early.get(each.id) ?? { kind: "waiting" };
      early.delete(each.id);
      transfers.push({ added: each, state, speed: null, sample: null, handed });
      rowById.set(each.id, transfers[transfers.length - 1]);
    }
  }

  function track(update: TransferUpdate) {
    const row = rowById.get(update.id);
    if (!row) {
      early.set(update.id, update.state);
      return;
    }
    const was = row.state;
    const state = update.state;
    if (state.kind === "running") {
      if (was.kind !== "running") row.sample = null;
      sample(row, state.done);
    }
    row.state = state;
    if (removing.delete(row.added.id) && state.kind === "cancelled") {
      transfers.splice(transfers.indexOf(row), 1);
      rowById.delete(row.added.id);
      return;
    }
    if (isActive(was) && !isActive(state)) {
      void refreshListing();
      localRefresh += 1;
    }
  }

  /** Works out `row`'s speed from the bytes `done` now, at most every
   * 400 ms, smoothed. */
  function sample(row: Row, done: number) {
    const now = performance.now();
    if (row.sample === null) {
      row.sample = { done, at: now };
      return;
    }
    if (now - row.sample.at < 400) return;
    const rate = ((done - row.sample.done) * 1000) / (now - row.sample.at);
    row.speed = row.speed === null ? rate : row.speed * 0.6 + rate * 0.4;
    row.sample = { done, at: now };
  }

  /** Uploads `paths` into the folder shown, asking first on a production
   * host and over files of the same name there. */
  async function upload(paths: string[]) {
    const id = browser;
    const folder = listing?.folder;
    if (
      phase.kind !== "connected" ||
      id === null ||
      folder === undefined ||
      paths.length === 0
    )
      return;
    error = null;
    const names = paths.map(baseName);
    let replaced: string[];
    try {
      replaced = await presentFiles(id, folder, names);
    } catch (reason) {
      error = String(reason);
      return;
    }
    askTransfer({
      kind: "upload",
      title: `Upload ${filesText(names)} to ${folder} on ${name}?`,
      replaced,
      where: `in ${folder}`,
      label: replaced.length > 0 ? "Replace" : "Upload",
      run: () =>
        void startTransfers(() => uploadFiles(id, folder, paths, track)),
    });
  }

  async function startTransfers(add: () => Promise<Added[]>) {
    try {
      list(await add());
    } catch (reason) {
      error = String(reason);
    }
  }

  async function chooseUploads() {
    const picked = await openDialog({
      multiple: true,
      title: `Upload to ${listing?.folder ?? ""} on ${name}`,
    }).catch(() => null);
    if (picked && picked.length > 0) void upload(picked);
  }

  /** Asks for a local folder, starting in the last one. */
  async function chooseFolder(title: string): Promise<string | null> {
    const picked = await openDialog({
      directory: true,
      title,
      defaultPath: downloadFolder ?? undefined,
    }).catch(() => null);
    return typeof picked === "string" ? picked : null;
  }

  /** Downloads the selected files into a folder picked, asking only over
   * local files of the same name. */
  async function download() {
    const id = browser;
    const folder = listing?.folder;
    const names = [...selected];
    if (id === null || folder === undefined || names.length === 0) return;
    // With the local pane open, into the folder it shows.
    const into =
      localOpen && localFolder
        ? localFolder
        : await chooseFolder(`Download ${filesText(names)} into`);
    if (into) await downloadInto(id, folder, names, into);
  }

  /** Downloads `names` of `folder` into `into`, asking over local files of the
   * same name. */
  async function downloadInto(
    id: number,
    folder: string,
    names: string[],
    into: string,
  ) {
    downloadFolder = into;
    error = null;
    let replaced: string[];
    try {
      replaced = await existingLocally(into, names);
    } catch (reason) {
      error = String(reason);
      return;
    }
    askTransfer({
      kind: "download",
      title: `Download ${filesText(names)} into ${into}?`,
      replaced,
      where: `in ${into}`,
      label: "Replace",
      run: () =>
        void startTransfers(() =>
          downloadFiles(id, folder, names, into, replaced, track),
        ),
    });
  }

  function toggle(entry: RemoteEntry) {
    selected = selected.includes(entry.name)
      ? selected.filter((name) => name !== entry.name)
      : [...selected, entry.name];
  }

  /** Waiting transfers taken off the list: their row goes once the core
   * has them cancelled. */
  const removing = new Set<number>();

  function cancel(row: Row) {
    if (row.state.kind === "waiting") removing.add(row.added.id);
    void cancelTransfer(row.added.id);
  }

  /** Sends `row` again as `add` does; refused, its button comes back. */
  function sendAgain(row: Row, add: () => Promise<Added>) {
    row.retried = true;
    void startTransfers(async () => {
      try {
        return [await add()];
      } catch (reason) {
        row.retried = false;
        throw reason;
      }
    });
  }

  /** Sends again a file the device could only take by overwriting it in
   * place, which the user now allows (#168). */
  function overwriteInPlace(row: Row) {
    const id = browser;
    if (id === null || row.state.kind !== "failed") return;
    const { local, remote } = row.added;
    sendAgain(row, () => sendFileInPlace(id, local, remote, track));
  }

  /** Sends again an upload the device said it has no room for, which the
   * user now wants tried anyway (#167). */
  function sendAnyway(row: Row) {
    const id = browser;
    if (id === null || row.state.kind !== "failed") return;
    const { id: was, local, remote } = row.added;
    // A kept part already takes room: go on from it, not from scratch.
    const goesOn = row.state.resumable;
    sendAgain(row, () =>
      goesOn
        ? resumeTransferAnyway(was, track)
        : sendFileAnyway(id, local, remote, track),
    );
  }

  /** Goes on from the part a failed or cancelled transfer kept, once it
   * is compared with the device's side and the user says yes (#164). */
  async function resume(row: Row) {
    if (row.state.kind !== "failed" && row.state.kind !== "cancelled") return;
    error = null;
    let offer;
    try {
      offer = await checkResume(row.added.id);
    } catch (reason) {
      error = String(reason);
      return;
    }
    const what = row.added.name;
    const over = offer.startsOver;
    // A device that gives no size has a total of 0: no size is shown then.
    const wholeSize = offer.total > 0 ? ` (${sizeText(offer.total)})` : "";
    transferQuestion = {
      kind: row.added.direction,
      title: over
        ? `Send ${what} again from the start?`
        : `Go on with ${what} from ${sizeText(offer.bytes)} of ${sizeText(offer.total)}?`,
      replaced: [],
      where: "",
      label: over ? "Send again" : "Resume",
      detail: over
        ? `The part already there cannot be gone on from: ${over}. The whole file${wholeSize} is sent again.`
        : `The ${sizeText(offer.bytes)} already there were checked: the file's size and time are as they were when it was started, and the last ${sizeText(offer.compared)} read back from both sides were equal. Only the rest is sent again.`,
      run: () => {
        void startTransfers(async () => {
          const added = await resumeTransfer(row.added.id, track);
          row.retried = true;
          return [added];
        });
      },
    };
    await tick();
    focusUncovered(transferConfirm);
  }

  /** A local file for the SCP form's send, with the path on the device
   * filled in: the platform's file folder and the file's name. */
  function chooseSendFile(local: string) {
    sendLocal = local;
    // A path typed by hand stays.
    if (sendRemote.trim() && sendRemote !== filledRemote) return;
    const folder = phase.kind === "transferOnly" ? phase.folder : null;
    const file = baseName(local.trim());
    sendRemote = folder ? joinPath(folder, file) : file;
    filledRemote = sendRemote;
  }

  async function pickSendFile() {
    const picked = await openDialog({
      title: `Send a file to ${name}`,
    }).catch(() => null);
    if (typeof picked === "string") chooseSendFile(picked);
  }

  async function pickFetchFolder() {
    const picked = await chooseFolder("Fetch into");
    if (picked) fetchInto = picked;
  }

  function send() {
    const id = browser;
    const local = sendLocal.trim();
    const remote = sendRemote.trim();
    if (id === null || !local || !remote) return;
    error = null;
    // The device cannot be asked whether the file is there.
    askTransfer({
      kind: "upload",
      title: `Send ${baseName(local)} to ${remote} on ${name}?`,
      replaced: [],
      where: "",
      label: "Send",
      run: () =>
        void startTransfers(async () => [
          await sendFile(id, local, remote, track),
        ]),
    });
  }

  async function fetchByPath() {
    const id = browser;
    const remote = fetchRemote.trim();
    const into = fetchInto.trim();
    if (id === null || !remote || !into) return;
    downloadFolder = into;
    error = null;
    const fileName = remote.split(/[/:]/).pop() ?? remote;
    let replaced: string[] = [];
    try {
      if (fileName) replaced = await existingLocally(into, [fileName]);
    } catch (reason) {
      error = String(reason);
      return;
    }
    askTransfer({
      kind: "download",
      title: `Fetch ${remote} into ${into}?`,
      replaced,
      where: `in ${into}`,
      label: "Replace",
      run: () =>
        void startTransfers(async () => [
          await fetchFile(id, remote, into, replaced.length > 0, track),
        ]),
    });
  }

  // ---- Files dragged out of the window ----

  /** A press on the name of `entry`: a drag once the pointer pulls. */
  function pressName(event: MouseEvent, entry: RemoteEntry) {
    if (event.button !== 0) return;
    pulled = false;
    if (!canPull(entry)) return;
    // No text is selected from here: the page sees no release after a drag, so
    // it would go on selecting, and the next press on what is selected would
    // drag that text instead.
    event.preventDefault();
    // What the press would have done besides.
    (event.target as Element).closest("button")?.focus();
    onPull(event, () => {
      if (!canPull(entry)) return;
      pulled = true;
      void pull(entry);
    });
  }

  const NOT_ASKED = "Not fetched: the program did not ask for the files";

  const canPull = (entry: RemoteEntry) =>
    dragsOut &&
    !pulling &&
    phase.kind === "connected" &&
    (entry.kind === "file" ||
      (entry.kind === "folder" && !folderRunning(folderResult)));

  /** Stops a folder dragged out that has a row and no run yet. */
  let stopPulled = $state<(() => void) | null>(null);

  /** Drags `entry` out, with the other ticked files if it is one of them, and
   * downloads into the folder it was dropped in. */
  async function pull(entry: RemoteEntry) {
    const id = browser;
    const folder = listing?.folder;
    if (id === null || folder === undefined) return;
    const picked = selected.includes(entry.name)
      ? files.filter((file) => selected.includes(file.name))
      : [entry];
    const what: Dragged =
      entry.kind === "folder"
        ? { kind: "folder", name: entry.name }
        : {
            kind: "files",
            files: picked.map(({ name, size, modified }) => ({
              name,
              size,
              modified,
            })),
          };
    // A folder has its row from the drop on, while the device is still listing
    // it: until its run is known, no other folder starts and closing asks.
    let run: {
      begin: (started: FolderStarted) => void;
      fail: (reason: string) => void;
    } | null = null;
    let settled = false;
    let unread = false;
    // Its states may come before the news of its run.
    const before: TransferUpdate[] = [];
    let update = (each: TransferUpdate) => {
      if (what.kind === "files") track(each);
      else before.push(each);
    };
    const stop = () => void stopDragOut(id).catch(() => null);
    const showRun = (label: string) => {
      if (run || settled) return;
      stopPulled = stop;
      void runStarted(label, 0, null, "folder", (each) => {
        update = each;
        return new Promise((begin, fail) => (run = { begin, fail }));
      });
    };
    const settle = () => {
      settled = true;
      // Not another drag's, which may still be waiting.
      if (stopPulled === stop) stopPulled = null;
    };
    const failed = (reason: string) => {
      if (run && !settled) run.fail(reason);
      else error = reason;
      settle();
    };
    const news = (news: DragNews) => {
      switch (news.kind) {
        case "files":
          return list(news.added, true);
        case "folder":
          if (settled) {
            // Said to have failed, just as its run began.
            void cancelFolder(news.started.run);
            void folderSummary(news.started.run).catch(() => null);
            return;
          }
          showRun(news.name);
          settle();
          if (run) {
            run.begin(news.started);
            before.splice(0).forEach(update);
          } else {
            // Another folder began meanwhile, and the tab shows one.
            void cancelFolder(news.started.run);
            void folderSummary(news.started.run).catch(() => null);
            error = `Not fetched: ${news.name}, because another folder is still on its way`;
          }
          return;
        case "failed":
          return failed(`Not fetched: ${news.reason}`);
        case "unused":
          // Before the drag's own end, it may be one let go over nothing.
          if (settled) return;
          if (run) failed(NOT_ASKED);
          else unread = true;
      }
    };
    pulling = true;
    error = null;
    try {
      const end = await dragOut(id, folder, what, news, (each) => update(each));
      if (end.kind === "handed" && what.kind === "folder") {
        if (unread) failed(NOT_ASKED);
        else showRun(what.name);
      }
      if (end.kind === "elsewhere")
        error =
          "Files can only be dropped in a folder of this computer. Use Download, then copy them there.";
      if (end.kind !== "into" || browser !== id) return;
      if (what.kind === "folder")
        await downloadFolderInto(id, folder, what.name, end.folder);
      else
        await downloadInto(
          id,
          folder,
          what.files.map((file) => file.name),
          end.folder,
        );
    } catch (reason) {
      error = String(reason);
    } finally {
      pulling = false;
    }
  }

  /** Fetches a file of the device's `dir` list, into the local folder of
   * the form; with none chosen yet, the form asks for it. */
  function fetchListed(remote: string) {
    fetchRemote = remote;
    if (fetchInto.trim()) void fetchByPath();
    else fetchIntoInput?.focus();
  }

  // ---- Files dropped from Explorer ----

  type DragPayload =
    | { type: "enter"; paths: string[]; position: { x: number; y: number } }
    | { type: "over"; position: { x: number; y: number } }
    | { type: "drop"; paths: string[]; position: { x: number; y: number } }
    | { type: "leave" };

  /** Whether the drop point (in physical pixels) is on this tab, shown
   * and with no question over it. */
  function over(position: { x: number; y: number }): boolean {
    if (!root) return false;
    const ratio = window.devicePixelRatio || 1;
    const element = document.elementFromPoint(
      position.x / ratio,
      position.y / ratio,
    );
    return (
      !!element &&
      root.contains(element) &&
      !root.querySelector(".backdrop, [data-files-login], [data-address-check]")
    );
  }

  function ondrag(payload: DragPayload) {
    const accepts = phase.kind === "connected" || phase.kind === "transferOnly";
    switch (payload.type) {
      case "enter":
      case "over":
        dragging = accepts && over(payload.position);
        break;
      case "drop":
        dragging = false;
        if (!accepts || !over(payload.position)) return;
        if (phase.kind === "connected") void upload(payload.paths);
        else if (payload.paths[0]) chooseSendFile(payload.paths[0]);
        break;
      case "leave":
        dragging = false;
        break;
    }
  }

  // ---- Showing transfers ----

  /** For each transfer, how many before it have not ended. */
  const activeBefore = $derived.by(() => {
    let active = 0;
    return transfers.map((row) => {
      const before = active;
      if (isActive(row.state)) active += 1;
      return before;
    });
  });

  /** The core's words as a sentence. */
  const sentence = (text: string) =>
    `${text.charAt(0).toUpperCase()}${text.slice(1)}.`;

  function percent(state: TransferState): number | null {
    if (state.kind !== "running" || !state.total) return null;
    return Math.min(100, Math.round((state.done * 100) / state.total));
  }

  const stateName = $derived(
    {
      starting: "connecting",
      credentials: "credentials",
      connecting: "connecting",
      connected: "connected",
      transferOnly: "transfer-only",
      failed: "failed",
      lost: "lost",
    }[phase.kind],
  );

  const files = $derived(
    (listing?.entries ?? []).filter((entry) => entry.kind === "file"),
  );
</script>

{#snippet folderFiles(
  list: string,
  item: string,
  files: { path: string; reason: string }[],
  count: number,
)}
  <ul {...{ [`data-files-folder-${list}`]: "" }}>
    {#each files as each, at (at)}
      <li {...{ [`data-files-folder-${item}`]: each.path }}>
        {each.path}: {each.reason}
      </li>
    {/each}
    {#if count > files.length}
      <li data-files-folder-more>
        and {count - files.length} more
      </li>
    {/if}
  </ul>
{/snippet}

{#snippet resuming(row: Row, resumable: boolean)}
  {#if resumable && !row.retried}
    <button
      type="button"
      class="small"
      data-transfer-action="resume"
      title="Go on from the part already there"
      onclick={() => void resume(row)}>Resume</button
    >
  {:else if row.added.resumeNote && !resumable}
    <p class="outcome note" data-transfer-resume-note>
      {row.added.resumeNote}
    </p>
  {/if}
{/snippet}

<div
  class="files"
  class:dragging
  bind:this={root}
  data-view="files"
  data-host={host}
  data-files-state={stateName}
  data-files-dragging={dragging || undefined}
  data-files-drag-out={dragsOut || undefined}
  data-files-pulling={pulling || undefined}
  data-environment={production ? "production" : undefined}
>
  <header>
    <h2>Files on {name}</h2>
    {#if production}
      <span class="production" data-files-production>Production</span>
    {/if}
    <details class="settings" data-files-settings>
      <summary>Settings</summary>
      <div class="settings-body">
        <label
          class="keep-times"
          title="Uploads and downloads give the finished file its source's modification time"
        >
          <input
            type="checkbox"
            name="files-keep-times"
            data-files-keep-times
            checked={keepTimes}
            onchange={(event) => {
              keepTimes = event.currentTarget.checked;
              if (browser !== null) void setKeepTimes(browser, keepTimes);
            }}
          />
          Keep file times
        </label>
        <label
          class="keep-times"
          title={phase.kind === "transferOnly"
            ? "How many transfers run at once (1 to 8). Over SCP each transfer is a separate login, and a one-time code is asked for each: 1 is the default"
            : "How many transfers to this host run at once (1 to 8). Use 1 for a device that takes one at a time"}
        >
          At once
          <input
            type="number"
            name="files-parallel"
            data-files-parallel
            min="1"
            max={PARALLEL_MAX}
            value={parallel}
            onchange={(event) => {
              const typed = Math.round(Number(event.currentTarget.value));
              parallel = Math.min(
                PARALLEL_MAX,
                Math.max(1, Number.isFinite(typed) ? typed : parallel),
              );
              chosenParallel = parallel;
              event.currentTarget.value = String(parallel);
              if (browser !== null) void setParallel(browser, parallel);
            }}
          />
          {#if phase.kind === "transferOnly"}
            <span data-files-parallel-note>(a separate login for each)</span>
          {/if}
        </label>
        {#if phase.kind === "transferOnly"}
          <label
            class="keep-times"
            title="Asks the device's scp to keep the file's time (scp -p). Some devices refuse the flag and then the transfer fails"
          >
            <input
              type="checkbox"
              name="files-keep-times-scp"
              data-files-keep-times-scp
              checked={keepTimesScp}
              onchange={(event) => {
                keepTimesScp = event.currentTarget.checked;
                if (browser !== null)
                  void setKeepTimesScp(browser, keepTimesScp);
              }}
            />
            Send file times over SCP (some devices refuse)
          </label>
        {/if}
      </div>
    </details>
    <span class="status" role="status" data-files-status>
      {#if phase.kind === "connecting" || phase.kind === "starting"}
        Connecting…
      {:else if phase.kind === "connected"}
        Connected
      {:else if phase.kind === "transferOnly"}
        No connection held: one is made for each transfer
      {:else if phase.kind === "lost"}
        Connection lost
      {:else}
        Not connected
      {/if}
    </span>
  </header>

  {#if phase.kind === "connected" || (phase.kind === "lost" && listing)}
    <form
      class="bar"
      onwheel={wheelSideways}
      onsubmit={(event) => {
        event.preventDefault();
        go(path);
      }}
    >
      <button
        type="button"
        class="icon"
        data-files-action="up"
        title="Up to the folder above"
        disabled={busy || phase.kind !== "connected" || !listing?.parent}
        onclick={() => listing?.parent && go(listing.parent)}
        ><ArrowUp size={15} aria-hidden="true" /><span class="visually-hidden"
          >Up</span
        ></button
      >
      <input
        name="files-path"
        aria-label="Path"
        data-files-path
        bind:this={pathInput}
        bind:value={path}
        autocomplete="off"
        spellcheck="false"
        disabled={phase.kind !== "connected"}
      />
      <button
        type="submit"
        class="go"
        disabled={busy || phase.kind !== "connected"}>Go</button
      >
      <button
        type="button"
        class="icon"
        data-files-action="refresh"
        title="List this folder again"
        disabled={busy || phase.kind !== "connected"}
        onclick={() => go("")}
        ><RefreshCw size={15} aria-hidden="true" /><span class="visually-hidden"
          >Refresh</span
        ></button
      >
      <button
        type="button"
        class="icon"
        data-files-action="new-folder"
        title="Make a folder here"
        disabled={busy || phase.kind !== "connected"}
        onclick={() => startNaming(null)}
        ><FolderPlus size={15} aria-hidden="true" /><span
          class="visually-hidden">New folder</span
        ></button
      >
      <button
        type="button"
        class="text"
        data-files-action="local-pane"
        aria-pressed={localOpen}
        title={localOpen
          ? "Hide this computer's folder"
          : "Show a folder of this computer beside the device's"}
        onclick={() => (localOpen = !localOpen)}
        ><PanelLeft size={15} aria-hidden="true" /><span class="label"
          >Local pane</span
        ></button
      >
      <button
        type="button"
        class="text"
        data-files-action="upload"
        title="Upload files into this folder (or drop them on the tab)"
        disabled={phase.kind !== "connected"}
        onclick={chooseUploads}
        ><Upload size={15} aria-hidden="true" /><span class="label first"
          >Upload</span
        ></button
      >
      <button
        type="button"
        class="text"
        data-files-action="upload-folder"
        title="Upload a whole folder into this folder"
        disabled={phase.kind !== "connected" || folderRunning(folderResult)}
        onclick={chooseUploadFolder}
        ><FolderUp size={15} aria-hidden="true" /><span class="label"
          >Upload folder</span
        ></button
      >
      <button
        type="button"
        class="text"
        data-files-action="sync"
        title="Compare a local folder with this folder and bring them level"
        disabled={phase.kind !== "connected" ||
          !listing ||
          folderRunning(folderResult)}
        onclick={() => (syncing = true)}
        ><FolderSync size={15} aria-hidden="true" /><span class="label"
          >Synchronise…</span
        ></button
      >
      <button
        type="button"
        class="text"
        data-files-action="download"
        title={selected.length > 0
          ? "Download the selected files into a folder"
          : "Select files to download"}
        disabled={phase.kind !== "connected" || selected.length === 0}
        onclick={download}
        ><Download size={15} aria-hidden="true" /><span class="label first"
          >Download</span
        >{selected.length > 1 ? ` (${selected.length})` : ""}</button
      >
    </form>
  {/if}

  {#if vaultLocked && (phase.kind === "lost" || phase.kind === "failed" || phase.kind === "transferOnly")}
    <div class="banner" role="alert" data-files-vault-locked>
      <span
        >The vault is locked: this tab logs in again once it is unlocked.</span
      >
      <button
        class="primary"
        data-files-action="unlock"
        onclick={() => (unlocking = true)}>Unlock</button
      >
    </div>
  {/if}
  {#if unlocking}
    <VaultUnlockCard
      window
      reason={`The vault is locked. Type the master password to connect to ${name} again.`}
      onunlocked={unlocked}
      oncancel={() => (unlocking = false)}
    />
  {/if}

  {#if phase.kind === "lost"}
    <div class="banner" role="alert" data-files-lost>
      <span data-files-reason>The connection was lost: {phase.reason}.</span>
      <button class="primary" data-files-action="reconnect" onclick={reconnect}
        >Reconnect</button
      >
    </div>
  {:else if phase.kind === "failed"}
    <div class="banner" role="alert" data-files-failed>
      <span data-files-reason>Not connected: {phase.reason}.</span>
      <button class="primary" data-files-action="reconnect" onclick={reconnect}
        >Connect again</button
      >
    </div>
  {/if}

  {#if waitsFor}
    <WaitsFor
      text={waitsFor}
      oncancel={() => {
        if (browser !== null) void cancelFiles(browser);
      }}
    />
  {/if}
  {#if notice}
    <p class="note" data-files-notice>{notice}</p>
  {/if}
  {#if error}
    <p class="error" role="alert" data-files-error>{error}</p>
  {/if}
  {#if folderResult}
    {@const result = folderResult}
    {@const summary = result.summary}
    {@const failed = summary?.failed ?? result.failures}
    {@const failedCount = summary?.failedCount ?? result.failed}
    {@const left = summary?.skipped ?? []}
    {@const leftCount = summary?.skippedCount ?? 0}
    {@const shownFailed = result.expanded
      ? failed
      : failed.slice(0, FOLDER_SHOWN)}
    {@const shownLeft = result.expanded ? left : left.slice(0, FOLDER_SHOWN)}
    {@const renamed = summary?.renamed ?? []}
    {@const renamedCount = summary?.renamedCount ?? 0}
    {@const shownRenamed = result.expanded
      ? renamed
      : renamed.slice(0, FOLDER_SHOWN)}
    <section
      class="note folder-result"
      data-files-folder-summary={summary ? "done" : "running"}
    >
      {#if summary}
        <p data-files-folder-line>
          {result.kind === "sync" ? "Synchronise" : "Folder"}
          {result.name}: {plural(summary.done, "file")} done ({sizeText(
            summary.bytes,
          )}){summary.deleted > 0
            ? `, ${plural(summary.deleted, "item")} deleted`
            : ""}{failedCount > 0
            ? `, ${failedCount} failed`
            : ""}{summary.cancelled > 0
            ? `, ${summary.cancelled} cancelled`
            : ""}{leftCount > 0 ? `, ${leftCount} skipped` : ""}{renamedCount >
          0
            ? `, ${renamedCount} saved under another name`
            : ""}.
        </p>
      {:else}
        <p data-files-folder-line>
          {result.kind === "sync" ? "Synchronise" : "Folder"}
          {result.name}: {#if result.run === null && result.total === 0}reading
            what is in it{:else}{folderEnded(result)} of {result.total} ended ({result.done}
            done, {result.failed} failed{result.skipped > 0
              ? `, ${result.skipped} skipped`
              : ""}, {folderLeft(result)} left){/if}
        </p>
        <progress max={Math.max(1, result.total)} value={folderEnded(result)}
        ></progress>
        <button
          type="button"
          data-files-folder-action="cancel"
          disabled={result.run === null && !stopPulled}
          title="Stop this folder: files not begun never start"
          onclick={() =>
            result.run === null
              ? stopPulled?.()
              : void cancelFolder(result.run)}>Cancel folder</button
        >
      {/if}
      {#if summary?.deletesHeld}
        <p data-files-folder-held>{summary.deletesHeld}</p>
      {/if}
      {#if shownFailed.length > 0}
        {@render folderFiles("failed", "failure", shownFailed, failedCount)}
      {/if}
      {#if shownLeft.length > 0}
        {@render folderFiles("skipped", "skip", shownLeft, leftCount)}
      {/if}
      {#if shownRenamed.length > 0}
        {@render folderFiles("renamed", "rename", shownRenamed, renamedCount)}
      {/if}
      {#if failed.length > FOLDER_SHOWN || left.length > FOLDER_SHOWN || renamed.length > FOLDER_SHOWN}
        <button
          type="button"
          data-files-folder-action="expand"
          onclick={() => (result.expanded = !result.expanded)}
          >{result.expanded ? "Show fewer" : "Show more"}</button
        >
      {/if}
      {#if summary}
        <button
          type="button"
          data-files-folder-action="dismiss"
          onclick={() => (folderResult = null)}>Dismiss</button
        >
      {/if}
    </section>
  {/if}

  {#if phase.kind === "transferOnly" && editing === null}
    <div class="scp" data-files-transfer-only>
      <div class="banner">
        <span
          >{phase.lists
            ? "This device has no file browser of its own; it can send and fetch a file by its path, and list a folder when asked."
            : "This device cannot list its files; it can send and fetch a file by its path."}
          <span class="muted" data-files-reason>({phase.reason})</span></span
        >
      </div>
      {#if phase.hint}
        <p class="note" data-files-hint>{phase.hint}</p>
      {/if}
      <p class="note" data-files-permissions-unavailable>
        Permissions cannot be changed here: this device offers transfer only
        (SCP, no SFTP).
      </p>
      {#if phase.lists}
        <DirList {browser} bind:path={dirPath} bind:dir onfetch={fetchListed} />
      {/if}
      <form
        class="scp-form"
        data-files-send
        onsubmit={(event) => {
          event.preventDefault();
          send();
        }}
      >
        <h3>Send a file</h3>
        <label>
          Local file
          <span class="row">
            <input
              name="files-send-local"
              bind:this={sendInput}
              bind:value={sendLocal}
              autocomplete="off"
              spellcheck="false"
              placeholder="Choose a file, or drop one on the tab"
              oninput={() => chooseSendFile(sendLocal)}
            />
            <button
              type="button"
              data-files-action="choose-send"
              onclick={pickSendFile}>Choose…</button
            >
          </span>
        </label>
        <label>
          Path on the device
          <input
            name="files-send-remote"
            bind:value={sendRemote}
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <div class="actions">
          <button
            type="button"
            data-files-action="send-folder"
            title="Send the files directly inside a folder, one by one, into the folder shown above"
            disabled={!phase.folder || folderRunning(folderResult)}
            onclick={chooseUploadFolder}>Send folder files…</button
          >
          <button
            type="submit"
            data-files-action="send"
            disabled={!sendLocal.trim() || !sendRemote.trim()}>Send</button
          >
        </div>
      </form>
      <form
        class="scp-form"
        data-files-fetch
        onsubmit={(event) => {
          event.preventDefault();
          void fetchByPath();
        }}
      >
        <h3>Fetch a file</h3>
        <label>
          Path on the device
          <input
            name="files-fetch-remote"
            bind:value={fetchRemote}
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <label>
          Local folder
          <span class="row">
            <input
              name="files-fetch-local"
              bind:this={fetchIntoInput}
              bind:value={fetchInto}
              autocomplete="off"
              spellcheck="false"
            />
            <button
              type="button"
              data-files-action="choose-fetch"
              onclick={pickFetchFolder}>Choose…</button
            >
          </span>
        </label>
        <div class="actions">
          <button
            type="button"
            data-files-action="edit-path"
            title="Open this text file in the editor"
            disabled={!fetchRemote.trim()}
            onclick={() => (editing = fetchRemote.trim())}>Edit</button
          >
          <button
            type="submit"
            data-files-action="fetch"
            disabled={!fetchRemote.trim() || !fetchInto.trim()}>Fetch</button
          >
        </div>
      </form>
      <p class="note" data-files-replaced>
        A file of that name on the device is replaced: this device cannot be
        asked whether one is there.
      </p>
    </div>
  {/if}

  {#if editing !== null}
    <FileEditor
      {browser}
      path={editing}
      host={name}
      {production}
      ondirty={(dirty) => (unsaved = dirty)}
      onclose={() => {
        editing = null;
        void refreshListing();
      }}
    />
  {:else if listing && (phase.kind === "connected" || phase.kind === "lost")}
    <div class="panes" data-files-panes={localOpen ? "two" : "one"}>
      {#if localOpen}
        <LocalPane
          bind:folder={localFolder}
          connected={phase.kind === "connected"}
          deviceName={name}
          deviceFolder={listing.folder}
          downloadCount={selected.length}
          refresh={localRefresh}
          onupload={(paths) => void upload(paths)}
          ondownload={() => void download()}
        />
      {/if}
      <div class="device">
        <FreeSpace {space} />
        <div class="table" data-files-folder={listing.folder}>
          <table>
            <thead>
              <tr>
                <th scope="col" class="select"
                  ><span class="visually-hidden">Selected</span></th
                >
                <th scope="col">Name</th>
                <th scope="col" class="number">Size</th>
                <th scope="col">Modified</th>
                <th scope="col">Permissions</th>
                <th scope="col"><span class="visually-hidden">Actions</span></th
                >
              </tr>
            </thead>
            <tbody>
              {#each listing.entries.slice(0, rowsShown) as entry (entry.name)}
                <tr
                  data-files-entry={entry.name}
                  data-kind={entry.kind}
                  data-selected={selected.includes(entry.name) || undefined}
                >
                  <td class="select">
                    {#if entry.kind === "file"}
                      <input
                        type="checkbox"
                        data-files-select={entry.name}
                        aria-label="Select {entry.name}"
                        checked={selected.includes(entry.name)}
                        disabled={phase.kind !== "connected"}
                        onchange={() => toggle(entry)}
                      />
                    {/if}
                  </td>
                  <td
                    class="name"
                    class:pulls={dragsOut &&
                      (entry.kind === "file" || entry.kind === "folder")}
                    onmousedown={(event) => pressName(event, entry)}
                  >
                    {#if entry.kind === "folder" || entry.kind === "link"}
                      <button
                        class="link"
                        data-files-open={entry.name}
                        title={entry.kind === "link"
                          ? "A link: open what it points to"
                          : "Open this folder"}
                        disabled={busy || phase.kind !== "connected"}
                        onclick={(event) => {
                          // From the keyboard there is no press before it.
                          if (!pulled || event.detail === 0) go(entry.name);
                        }}
                      >
                        {#if entry.kind === "folder"}
                          <Folder size={14} aria-hidden="true" />
                        {:else}
                          <Link size={14} aria-hidden="true" />
                        {/if}
                        {entry.name}</button
                      >
                    {:else}
                      <span class="plain"
                        ><FileIcon
                          size={14}
                          aria-hidden="true"
                        />{entry.name}</span
                      >
                    {/if}
                  </td>
                  <td class="number"
                    >{entry.kind === "folder" ? "" : sizeText(entry.size)}</td
                  >
                  <td class="when">{timeText(entry.modified)}</td>
                  <td class="mono">{entry.permissions ?? ""}</td>
                  <td class="actions">
                    <div>
                      {#if entry.kind === "file"}
                        <button
                          data-files-entry-action="edit"
                          title="Open this text file in the editor"
                          disabled={busy || phase.kind !== "connected"}
                          onclick={() =>
                            (editing = joinPath(listing!.folder, entry.name))}
                          ><Pencil size={12} aria-hidden="true" /><span
                            class="label">Edit</span
                          ></button
                        >
                      {/if}
                      {#if entry.kind === "folder"}
                        <button
                          data-files-entry-action="download-folder"
                          title="Download this folder and everything in it"
                          disabled={busy ||
                            phase.kind !== "connected" ||
                            folderRunning(folderResult)}
                          onclick={() => chooseDownloadFolder(entry)}
                          ><span class="narrow"
                            ><Download size={12} aria-hidden="true" /></span
                          ><span class="label">Download</span></button
                        >
                      {/if}
                      <button
                        data-files-entry-action="permissions"
                        title="See and change the mode of this {entry.kind ===
                        'folder'
                          ? 'folder'
                          : 'file'}"
                        disabled={busy || phase.kind !== "connected"}
                        onclick={() => (permissioning = entry)}
                        ><span class="narrow"
                          ><LockKeyhole size={12} aria-hidden="true" /></span
                        ><span class="label">Permissions…</span></button
                      >
                      <button
                        data-files-entry-action="rename"
                        title="Rename this {entry.kind === 'folder'
                          ? 'folder'
                          : 'file'}"
                        disabled={busy || phase.kind !== "connected"}
                        onclick={() => startNaming(entry)}
                        ><span class="narrow"
                          ><TextCursorInput
                            size={12}
                            aria-hidden="true"
                          /></span
                        ><span class="label">Rename</span></button
                      >
                      <button
                        class="danger"
                        data-files-entry-action="delete"
                        title={entry.kind === "folder"
                          ? "Delete this folder (it must be empty)"
                          : "Delete this file"}
                        disabled={busy || phase.kind !== "connected"}
                        onclick={() => remove(entry)}
                        ><span class="narrow"
                          ><Trash2 size={12} aria-hidden="true" /></span
                        ><span class="label">Delete</span></button
                      >
                    </div>
                  </td>
                </tr>
              {:else}
                <tr
                  ><td colspan="6" class="muted" data-files-empty
                    >This folder is empty.</td
                  ></tr
                >
              {/each}
            </tbody>
          </table>
        </div>
        {#if listing.entries.length > rowsShown}
          <p class="note" data-files-cut>
            Only the first {rowsShown} of {listing.entries.length} entries are shown.
            <button
              data-files-show-more
              onclick={() => (rowsShown += ROWS_SHOWN)}>Show more</button
            >
          </p>
        {/if}
        {#if phase.kind === "connected" && files.length > 0 && selected.length === 0}
          <p class="note hint">
            {dragsOut
              ? "Tick files to download them, or drag a name to the desktop or a folder"
              : "Tick files to download them"}; drop files on the tab to upload
            them here.
          </p>
        {/if}
      </div>
    </div>
  {/if}

  {#if transfers.length > 0}
    <section class="transfers" aria-label="Transfers" data-files-transfers>
      <h3>Transfers</h3>
      <ol>
        {#each transfers as row, index (row.added.id)}
          {@const state = row.state}
          <li
            data-transfer={row.added.id}
            data-transfer-name={row.added.name}
            data-direction={row.added.direction}
            data-transfer-state={state.kind}
          >
            <div class="line">
              <span
                class="direction"
                title={row.added.direction === "upload" ? "Upload" : "Download"}
              >
                {#if row.added.direction === "upload"}
                  <ArrowUp size={14} aria-hidden="true" />
                {:else}
                  <ArrowDown size={14} aria-hidden="true" />
                {/if}
                <span class="visually-hidden"
                  >{row.added.direction === "upload"
                    ? "Upload"
                    : "Download"}</span
                >
              </span>
              <span
                class="transfer-name"
                title={row.added.direction === "upload"
                  ? `${row.added.local} → ${row.added.remote}`
                  : `${row.added.remote} → ${row.handed ? "where it was dropped" : row.added.local}`}
                >{row.added.name}{#if row.added.savedAs}<span
                    class="muted"
                    data-transfer-saved-as={row.added.savedAs}
                    >{` as ${row.added.savedAs}`}</span
                  >{/if}</span
              >
              <span class="what" data-transfer-progress>
                {#if state.kind === "waiting"}
                  {@const before = activeBefore[index]}
                  Waiting{before > 0 ? ` (after ${before})` : ""}
                {:else if state.kind === "connecting"}
                  Connecting…
                {:else if state.kind === "running"}
                  {sizeText(state.done)}{state.total !== null
                    ? ` of ${sizeText(state.total)}`
                    : ""}
                {:else if state.kind === "verifying"}
                  <span data-transfer-verifying>Checking on the device…</span>
                {:else if state.kind === "done"}
                  Done, {sizeText(state.bytes)}
                {:else if state.kind === "failed" && state.leftOut}
                  <span data-transfer-left-out>Skipped</span>
                {:else if state.kind === "failed"}
                  Failed
                {:else}
                  Cancelled
                {/if}
              </span>
              {#if state.kind === "running"}
                <span class="speed" data-transfer-speed
                  >{row.speed === null
                    ? ""
                    : `${sizeText(Math.round(row.speed))}/s`}</span
                >
              {/if}
              {#if isActive(state)}
                <button
                  type="button"
                  class="small"
                  data-transfer-action="cancel"
                  title={state.kind === "waiting"
                    ? "Take it off the list"
                    : "Stop this transfer"}
                  onclick={() => cancel(row)}
                  >{state.kind === "waiting" ? "Remove" : "Cancel"}</button
                >
              {/if}
            </div>
            {#if state.kind === "running"}
              {@const done = percent(state)}
              <div
                class="bar-track"
                role="progressbar"
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={done ?? undefined}
              >
                <div class="bar-fill" style:width="{done ?? 0}%"></div>
              </div>
            {:else if state.kind === "done"}
              <p class="outcome" data-transfer-outcome>
                {state.checked ? "The size was checked." : sentence(state.size)}
              </p>
              {#if state.placed}
                <p class="outcome" data-transfer-placed>
                  {sentence(state.placed)}
                </p>
              {/if}
              {#if state.time}
                <p class="outcome note" data-transfer-time>
                  {sentence(state.time)}
                </p>
              {/if}
              {#if state.restarted}
                <p class="outcome note" data-transfer-restarted>
                  Sent whole again: {state.restarted}.
                </p>
              {/if}
              <TransferVerification verification={state.verification} />
              {#if state.hashes}
                <dl class="hashes">
                  <dt>MD5</dt>
                  <dd data-transfer-hash="md5">
                    <code>{state.hashes.md5}</code>
                    <CopyButton
                      compact
                      value={state.hashes.md5}
                      what="the MD5"
                    />
                  </dd>
                  <dt>SHA-256</dt>
                  <dd data-transfer-hash="sha256">
                    <code>{state.hashes.sha256}</code>
                    <CopyButton
                      compact
                      value={state.hashes.sha256}
                      what="the SHA-256"
                    />
                  </dd>
                </dl>
              {/if}
            {:else if state.kind === "failed"}
              {#if !state.notEnoughSpace}
                <p
                  class="outcome {state.leftOut ? 'note' : 'error'}"
                  data-transfer-outcome
                >
                  <span data-transfer-reason>{state.reason}</span>
                </p>
              {/if}
              <TransferVerification mismatch={state.checksum} />
              {#if state.hint}
                <p class="outcome note" data-transfer-hint>{state.hint}</p>
              {/if}
              {#if !state.notEnoughSpace || state.resumable}
                <p class="outcome note" data-transfer-partial>
                  {sentence(state.partial)}
                </p>
              {/if}
              {@render resuming(row, state.resumable)}
              {#if state.notEnoughSpace}
                <NotEnoughSpace
                  space={state.notEnoughSpace}
                  kept={state.resumable}
                >
                  {#if !row.retried}
                    <button
                      type="button"
                      class="small"
                      data-transfer-action="send-anyway"
                      title="Send it even though the device says there is no room"
                      onclick={() => sendAnyway(row)}>Try anyway</button
                    >
                  {/if}
                </NotEnoughSpace>
              {/if}
              {#if state.inPlaceOnly && !row.retried}
                <button
                  type="button"
                  class="small"
                  data-transfer-action="overwrite-in-place"
                  title="Write the file over the old one, in place"
                  onclick={() => overwriteInPlace(row)}
                  >Overwrite in place</button
                >
              {/if}
            {:else if state.kind === "cancelled"}
              <p class="outcome note" data-transfer-outcome>
                <span data-transfer-partial>{sentence(state.partial)}</span>
              </p>
              {@render resuming(row, state.resumable)}
            {/if}
          </li>
        {/each}
      </ol>
    </section>
  {/if}

  {#if phase.kind === "credentials"}
    <div data-files-login>
      <LoginQuestions
        prompt={loginForm(name, phase.why)}
        filled={[username]}
        ready={true}
        onanswer={logIn}
        oncancel={() =>
          (phase = { kind: "failed", reason: "no login was given" })}
      />
    </div>
  {/if}
  {#if moved}
    {@const asked = moved}
    <AddressCheck
      changes={asked.changes}
      ongo={() => void confirmAddress(asked)}
      onstop={() => (moved = null)}
    />
  {/if}
  {#if hostKey && !moved}
    {#key hostKey.key}
      <HostKeyCheck
        question={hostKey.question}
        {workspace}
        ready={browser !== null}
        ondecide={decide}
      />
    {/key}
  {/if}
  {#if prompt && !moved}
    {#key prompt.key}
      <LoginQuestions
        prompt={prompt.prompt}
        ready={browser !== null}
        onanswer={answer}
        oncancel={cancelPrompt}
      />
    {/key}
  {/if}
  {#if permissioning && browser !== null && listing}
    <PermissionsDialog
      id={browser}
      folder={listing.folder}
      entry={permissioning.name}
      {name}
      {production}
      onchanged={(entry: string, changed: Permissions) => {
        notice = `The permissions of ${entry} are now ${changed.text} (${changed.octal}).`;
        void refreshListing();
      }}
      onclose={() => (permissioning = null)}
    />
  {/if}
  {#if naming}
    {@const current = naming}
    <div
      class="backdrop"
      use:overTab
      role="dialog"
      tabindex="-1"
      aria-label={current.entry ? `Rename ${current.entry.name}` : "New folder"}
      onkeydown={(event) => escape(event, () => (naming = null))}
    >
      <form
        class="card"
        data-files-name-form={current.entry ? "rename" : "new-folder"}
        onsubmit={(event) => {
          event.preventDefault();
          submitName();
        }}
      >
        <h3>{current.entry ? `Rename ${current.entry.name}` : "New folder"}</h3>
        <label>
          Name
          <input
            name="files-name"
            bind:this={nameInput}
            bind:value={current.value}
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <div class="actions">
          <button
            type="button"
            data-files-name-action="cancel"
            onclick={() => (naming = null)}>Cancel</button
          >
          <button
            type="submit"
            data-files-name-action="save"
            disabled={!current.value.trim()}
            >{current.entry ? "Rename" : "Make folder"}</button
          >
        </div>
      </form>
    </div>
  {/if}
  {#if confirming}
    {@const question = confirming}
    <div
      class="backdrop"
      use:overTab
      role="dialog"
      tabindex="-1"
      aria-labelledby="files-confirm-title"
      data-files-confirm
      data-environment="production"
      onkeydown={(event) => escape(event, () => (confirming = null))}
    >
      <div class="card">
        <h3 id="files-confirm-title">{question.text}</h3>
        <p>{name} is a production host.</p>
        <div class="actions">
          <button
            type="button"
            data-files-confirm-action="cancel"
            bind:this={cancelButton}
            onclick={() => (confirming = null)}>Cancel</button
          >
          <button
            type="button"
            class="danger"
            data-files-confirm-action="confirm"
            onclick={() => {
              // Read before clearing: `question` follows `confirming`.
              const run = question.run;
              confirming = null;
              run();
            }}>{question.label}</button
          >
        </div>
      </div>
    </div>
  {/if}
  {#if syncing && browser !== null && listing}
    <SyncDialog
      id={browser}
      folder={listing.folder}
      {name}
      {production}
      choose={() =>
        chooseFolder(
          `Synchronise a folder with ${listing?.folder ?? ""} on ${name}`,
        )}
      onstart={(plan, anyway, del, clocks) =>
        void runSync(plan, anyway, del, clocks)}
      onclose={() => (syncing = false)}
    />
  {/if}
  {#if transferQuestion}
    {@const question = transferQuestion}
    {@const asksProduction = question.kind === "upload" && production}
    <div
      class="backdrop"
      use:overTab
      role="dialog"
      tabindex="-1"
      aria-labelledby="files-transfer-title"
      data-files-transfer-confirm={question.kind}
      data-files-replace={question.replaced.length}
      data-environment={asksProduction ? "production" : undefined}
      onkeydown={(event) => escape(event, () => answerTransfer(false))}
    >
      <div class="card">
        <h3 id="files-transfer-title">{question.title}</h3>
        {#if question.detail}
          <p data-files-transfer-detail>{question.detail}</p>
        {/if}
        {#if question.hidden && question.hidden.length > 0}
          <p>
            Hidden files and folders come too. Programs may read their settings
            from them:
          </p>
          <ul class="replaced" data-files-folder-hidden>
            {#each question.hidden.slice(0, 8) as path, at (at)}
              <li>{path}</li>
            {/each}
            {#if (question.hiddenCount ?? question.hidden.length) > 8}
              <li>
                and {(question.hiddenCount ?? question.hidden.length) - 8} more
              </li>
            {/if}
          </ul>
        {/if}
        {#if question.skipped && question.skipped.length > 0}
          <p data-files-folder-left-out>
            {plural(question.skippedCount ?? question.skipped.length, "item")} left
            out:
          </p>
          <ul class="replaced" data-files-folder-skipped>
            {#each question.skipped.slice(0, 8) as each, at (at)}
              <li data-files-folder-skip={each.path}>
                {each.path}: {each.reason}
              </li>
            {/each}
            {#if (question.skippedCount ?? question.skipped.length) > 8}
              <li>
                and {(question.skippedCount ?? question.skipped.length) - 8} more
              </li>
            {/if}
          </ul>
        {/if}
        {#if asksProduction}
          <p data-files-transfer-production>{name} is a production host.</p>
        {/if}
        {#if question.replaced.length > 0}
          <p>
            {question.replaced.length === 1
              ? "A file of this name is already there"
              : "Files of these names are already there"}
            {question.where}; {question.kind === "upload"
              ? "uploading"
              : "downloading"} replaces {question.replaced.length === 1
              ? "it"
              : "them"}:
          </p>
          <ul class="replaced">
            {#each question.replaced as replaced (replaced)}
              <li data-files-replace-name={replaced}>{replaced}</li>
            {/each}
          </ul>
        {/if}
        <div class="actions">
          <button
            type="button"
            data-files-transfer-action="cancel"
            bind:this={transferCancel}
            onclick={() => answerTransfer(false)}>Cancel</button
          >
          <button
            type="button"
            class={asksProduction ? "danger" : ""}
            data-files-transfer-action="confirm"
            bind:this={transferConfirm}
            onclick={() => answerTransfer(true)}>{question.label}</button
          >
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .files {
    position: relative;
    height: 100%;
    min-height: 0;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    /* Clear of the side view's fold handle, which hangs 7px into this view
       from the panel edge and would sit over the select boxes. */
    padding: var(--space-3) var(--space-3) var(--space-3)
      calc(var(--space-3) + 10px);
    overflow: hidden;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .files[data-environment="production"] {
    border-left: 3px solid var(--env-production);
  }

  .files.dragging {
    outline: 2px dashed var(--accent);
    outline-offset: -4px;
  }

  header {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-2);
    align-items: baseline;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
    overflow-wrap: anywhere;
  }

  .production {
    padding: 0 var(--space-1);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: var(--weight-bold);
    color: var(--on-env-production);
    background: var(--env-production);
  }

  /* The settings sit in a menu, so that they add no line to the header
     (800x520: the panes need the height). */
  .settings {
    position: relative;
    margin-left: auto;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .settings summary {
    cursor: pointer;
    list-style: none;
  }

  .settings summary::-webkit-details-marker {
    display: none;
  }

  .settings-body {
    position: absolute;
    right: 0;
    z-index: 5;
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
    margin-top: var(--space-1);
    padding: var(--space-2);
    width: max-content;
    max-width: 24rem;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-raised);
    box-shadow: var(--shadow-small);
  }

  .keep-times {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .status {
    color: var(--muted);
    text-align: right;
  }

  .bar {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
    /* One row, scrolled sideways when narrow: a wrapped toolbar took the
       height the panes' listings need (800x520). No scrollbar: see
       sideways.ts. */
    overflow-x: auto;
    scrollbar-width: none;
    flex: none;
    container: files-bar / inline-size;
  }

  .bar > :global(*) {
    flex-shrink: 0;
  }

  .bar > input {
    flex-shrink: 1;
  }

  .bar input {
    flex: 1;
    min-width: 6rem;
    font-family: var(--font-mono);
  }

  button.icon {
    display: inline-grid;
    place-items: center;
    width: var(--control-height);
    height: var(--control-height);
    padding: 0;
  }

  button.text {
    position: relative;
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    padding: 0 var(--space-2);
    white-space: nowrap;
  }

  .banner {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
    padding: var(--space-2);
    background: var(--surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }

  .note,
  .muted {
    margin: 0;
    color: var(--muted);
  }

  .hint {
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .panes {
    flex: 1;
    /* The listings stay usable whatever is above and below them; the
       transfers list gives way (the tab scrolls its own overflow). */
    min-height: 9rem;
    display: flex;
    gap: var(--space-3);
  }

  .device {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .table {
    flex: 1;
    min-height: 0;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    container: files-table / inline-size;
    /* Its sticky header stays under the forms over the tab. */
    isolation: isolate;
    /* What scrolls into view (a click, Tab) stops below that header, not
       under it. */
    scroll-padding-top: var(--control-height);
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th {
    position: sticky;
    top: 0;
    /* Over the rows' buttons, which are positioned too. */
    z-index: 1;
    text-align: left;
    font-weight: var(--weight-semibold);
    color: var(--muted);
    background: var(--surface);
  }

  th,
  td {
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }

  th.select,
  td.select {
    width: 1.5rem;
    padding-right: 0;
  }

  tr[data-selected] td {
    background: var(--surface);
  }

  .number {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }

  .when {
    font-variant-numeric: tabular-nums;
  }

  .mono {
    font-family: var(--font-mono);
  }

  td.name {
    width: 100%;
    min-width: 8rem;
    max-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .name button.link,
  .name .plain {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Pulled, a name is dragged, not marked as text. */
  .name.pulls {
    user-select: none;
  }

  .name.pulls .plain {
    cursor: grab;
  }

  button.link {
    min-height: 0;
    padding: 0;
    color: var(--accent);
    background: none;
    border: none;
    text-align: left;
  }

  td.actions > div {
    display: flex;
    gap: var(--space-1);
    justify-content: flex-end;
  }

  td.actions button,
  button.small {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  /* Four on every row: quiet until the pointer or the keys are there. */
  td.actions button {
    position: relative;
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    border-color: transparent;
    color: var(--muted);
  }

  td.actions button:is(:hover, :focus-visible):not(:disabled) {
    border-color: var(--control-border);
    color: var(--text);
  }

  td.actions button.danger:is(:hover, :focus-visible):not(:disabled) {
    border-color: var(--danger);
    color: var(--danger);
  }

  .narrow {
    display: none;
  }

  /* Enter does the same: no main button of the tab. */
  button.go {
    padding: 0 var(--space-3);
    color: var(--text);
    background: transparent;
    border-color: var(--control-border);
    font-weight: normal;
  }

  /* Without the room for words the buttons are their icons (their titles say
     what they do): the path and the names need it. */
  @container files-bar (max-width: 60rem) {
    .label:not(.first) {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }

  /* The two that a visit is for keep their words longest. */
  @container files-bar (max-width: 38rem) {
    .label.first {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }

  @container files-table (max-width: 60rem) {
    .label {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }

    .narrow {
      display: contents;
    }
  }

  button.danger {
    color: var(--danger);
    border-color: var(--danger);
  }

  .scp {
    display: grid;
    gap: var(--space-2);
    overflow: auto;
    min-height: 0;
  }

  .scp-form {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  .scp-form label,
  .card label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .scp-form input {
    font-family: var(--font-mono);
  }

  .row {
    display: flex;
    gap: var(--space-1-5);
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .transfers {
    flex: 0 1 auto;
    max-height: 40%;
    display: grid;
    grid-template-rows: auto 1fr;
    gap: var(--space-1);
    min-height: 0;
  }

  .transfers ol {
    margin: 0;
    padding: 0;
    list-style: none;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .transfers li {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-1-5) var(--space-2);
    border-bottom: 1px solid var(--border);
  }

  .transfers li:last-child {
    border-bottom: none;
  }

  .line {
    display: flex;
    gap: var(--space-2);
    align-items: center;
  }

  .direction {
    display: inline-grid;
    place-items: center;
    color: var(--muted);
  }

  .transfer-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
  }

  .what,
  .speed {
    color: var(--muted);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  .bar-track {
    height: 4px;
    background: var(--surface);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }

  .bar-fill {
    height: 100%;
    background: var(--accent);
  }

  .outcome {
    margin: 0;
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .hashes {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-0-5) var(--space-2);
    margin: 0;
    font-size: var(--text-xs);
  }

  .hashes dt {
    color: var(--muted);
  }

  .hashes dd {
    display: flex;
    gap: var(--space-1);
    align-items: center;
    margin: 0;
    min-width: 0;
  }

  .hashes code {
    overflow-wrap: anywhere;
    font-family: var(--font-mono);
  }

  .folder-result ul {
    margin: var(--space-2) 0;
    padding-left: var(--space-4);
    max-height: 10rem;
    overflow: auto;
    font-family: var(--font-mono);
  }

  .replaced {
    margin: 0;
    padding-left: var(--space-4);
    max-height: 10rem;
    overflow: auto;
    font-family: var(--font-mono);
  }

  /* Over this tab only: the other panes stay usable (#74). */
  .backdrop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(24rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  .card p {
    margin: 0;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
