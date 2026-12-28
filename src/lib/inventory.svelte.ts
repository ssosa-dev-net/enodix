// The open workspace as the interface shows it: the tree, the selected
// item, which folders are expanded, and the dialog in front, plus the user's
// edits. Every edit is made by the core, which writes the files and returns
// the reloaded workspace.

import { schedulesChanged } from "./scheduleNotice.svelte";
import { untrack } from "svelte";
import { save } from "@tauri-apps/plugin-dialog";
import {
  planAgain,
  approveSavedJob,
  planSavedJob,
  savedJobQuestion,
  type FileJobQuestion,
  type JobSettings,
  type JobStep,
  type ShownPlan,
  type JobTarget,
  type SavedJob,
} from "./jobs";
import {
  deleteCheckRule,
  saveCheckRule as writeCheckRule,
  type CheckRule,
} from "./checks";
import { FILTER_MATCHES, filterCondition } from "./filterEditor";
import { kindOf, type JobKind } from "./jobTabs.svelte";
import { keyMark } from "./keys";
import { NO_WORKSPACE, belongsElsewhere, type WorkspaceRoot } from "./madeFor";
import { hostSavesDone, queueSave } from "./hostSaves";
import {
  addNeighbours as writeNeighbours,
  type AddReport,
  type NewHost,
} from "./neighbours";
import { heldSetting } from "./policy.svelte";
import { openJobTab, openView } from "./views";
import { approvalsChanged } from "./approvals.svelte";
import { visible } from "./visible";
import * as api from "./workspace";
import type {
  Edited,
  EffectiveSettings,
  FilterView,
  Folder,
  Host,
  Origin,
  PasteSafety,
  Role,
  SavedFilter,
  Settings,
  WorkspaceView,
} from "./workspace";

/** A tree item: a host (by id) or a folder (by path; "" is the root). */
export type Item =
  { kind: "host"; id: string } | { kind: "folder"; path: string };

export interface DialogField {
  name: string;
  label: string;
  value: string;
  /** A choice instead of free text. */
  options?: { value: string; label: string }[];
  /** Several lines of text, one value per line. */
  multiline?: boolean;
  /** A tick box: the value is "true" or "false". */
  checkbox?: boolean;
  /** What the field is for, below it. */
  hint?: string;
}

/** A small form in front of the window, for names, moves and confirmations. */
export interface DialogRequest {
  title: string;
  message?: string;
  /** Lines shown in a scrolling list below the message (files, hosts). */
  list?: string[];
  fields: DialogField[];
  /** The folder a new host goes to: what it takes from there is shown. */
  hostIn?: string;
  confirm: string;
  danger?: boolean;
  /** The `keyMark` at the user's action, for a question that waits for an
   * answer of the core first: if the keyboard moved meanwhile, a key meant
   * for elsewhere must not confirm it. */
  asked?: number;
  /** Resolves to an error to show, or null to close the dialog. */
  onconfirm: (values: Record<string, string>) => Promise<string | null>;
}

/** The open workspace: always replaced whole, never changed in place, so a
 * change inside it is not followed. Following it costs with thousands of
 * hosts. */
let openWorkspace = $state.raw<WorkspaceView | null>(null);

export const inventory = $state({
  get workspace() {
    return openWorkspace;
  },
  set workspace(workspace) {
    openWorkspace = workspace;
  },
  /** Why the workspace could not be opened, if it could not. */
  openError: null as string | null,
  /** Why the last edit failed, if it did: in the Hosts and Snippets views,
   * or at the bottom of the main window while neither is shown. */
  editError: null as string | null,
  /** The item selected alone; null with nothing or several selected. */
  selected: null as Item | null,
  /**
   * The hosts of a selection of several (#110), by id: two or more, or
   * none. While it holds hosts, `selected` is null, so whatever follows
   * one item (the details sheet, Ctrl+Shift+D) does not apply. Change it
   * through `select`, `clickHost` and `clearSelection`.
   */
  several: [] as string[],
  /**
   * Whether the details sheet is open over the side view (#64): it shows
   * the selected host or folder, following the selection.
   */
  details: false,
  expanded: {} as Record<string, boolean>,
  dialog: null as DialogRequest | null,
  /** While dragging: the folder the item would be dropped into. */
  dropTarget: null as string | null,
  /** Whether the Ctrl+K palette is open. */
  palette: false,
  /** The saved filter the tree is viewed through, by name. */
  activeFilter: null as string | null,
  /** The words typed in the Hosts view's filter field ("" for none). */
  query: "",
  /** What the active filter and the typed words show; null shows
   * everything. */
  filterView: null as { hosts: Set<string>; folders: Set<string> } | null,
  /**
   * The folder the CSV import tab was last opened on (its target while no
   * preview is shown); null until it is opened in this workspace.
   */
  csvImport: null as string | null,
  /** The same for the Nornir import tab. */
  nornirImport: null as string | null,
  /** The same for the SSH config import tab. */
  sshConfigImport: null as string | null,
  /** The same for the tabs importing another terminal's sessions, by tool. */
  sessionImport: {} as Partial<Record<SessionTool, string>>,
  /**
   * What the last rename or move could not bring along (#99): history
   * left where it was and references not rewritten; null when it brought
   * everything.
   */
  moveReport: null as MoveReport | null,
  /** What the last "Export hosts…" saved, until it is dismissed. */
  exportNotice: null as string | null,
});

/**
 * The root of the workspace shown now, for what is made from it: a form, a
 * question, a tab. Whatever it asks for later names that workspace, not the
 * one shown by then, whose `core-sw1` is another device; the core refuses it
 * while another is open (#518). So take it as the form or the question is
 * made (a component's setup), never as its button is pressed. Empty with no
 * workspace open, which the core refuses too.
 */
export function workspaceHere(): WorkspaceRoot {
  return untrack(() => inventory.workspace?.root ?? NO_WORKSPACE);
}

/** What a rename or move of `item` (its new path) could not bring along. */
export interface MoveReport {
  item: string;
  left: api.LeftHistory[];
  notRewritten: api.Problem[];
}

type HostsMovedListener = (moves: api.HostMove[], root: WorkspaceRoot) => void;
const hostsMovedListeners = new Set<HostsMovedListener>();

/**
 * Calls `listener` after every rename or move that changed host ids, with
 * the moves and the workspace's root (what holds a host id follows it:
 * session tabs, config history tabs). Returns the unsubscribe function.
 */
export function onHostsMoved(listener: HostsMovedListener): () => void {
  hostsMovedListeners.add(listener);
  return () => hostsMovedListeners.delete(listener);
}

type HostsDeletedListener = (
  gone: (id: string) => boolean,
  root: WorkspaceRoot,
) => void;
const hostsDeletedListeners = new Set<HostsDeletedListener>();

/**
 * Calls `listener` after every delete made here, with whether a host id was
 * among what went, and the workspace's root: a new host that takes the id is
 * another one. Returns the unsubscribe function.
 */
export function onHostsDeleted(listener: HostsDeletedListener): () => void {
  hostsDeletedListeners.add(listener);
  return () => hostsDeletedListeners.delete(listener);
}

/**
 * Opens a job tab running a snippet on `target`, called `label`; at the
 * pre-flight of `planned` if given (whatever its step), planned in the
 * workspace `workspace`.
 */
export function openJob(
  target: JobTarget,
  label: string,
  planned: ShownPlan | null = null,
  workspace: WorkspaceRoot = workspaceHere(),
) {
  openJobTab({
    kind: planned ? kindOf(planned) : "snippet",
    workspace,
    target,
    label,
    planned,
  });
}

/** Opens a job tab of `kind`, not planned yet, for the workspace open now. */
function openNewJob(kind: JobKind, target: JobTarget, label: string) {
  const workspace = workspaceHere();
  openJobTab({ kind, workspace, target, label, planned: null });
}

/**
 * "Go on anyway" (#488): opens a job tab at the pre-flight of the kept run
 * `run` of the workspace `workspace` again, on the hosts it did not try,
 * which are all logged in to.
 */
export async function goOnAnyway(workspace: WorkspaceRoot, run: string) {
  const { target, plan } = await planAgain(workspace, run, true);
  openJobTab({
    kind: kindOf(plan),
    workspace,
    target,
    label: jobTargetLabel(target),
    planned: plan,
    goOnAnyway: true,
  });
}

/**
 * Opens a job tab filling in vendor, model, serial number and OS version
 * of `target`'s hosts from their devices.
 */
export function openEnrich(target: JobTarget, label: string) {
  openNewJob("enrich", target, label);
}

/** Opens a job tab asking `target`'s hosts for their neighbours. */
export function openNeighbourSearch(target: JobTarget, label: string) {
  openNewJob("neighbours", target, label);
}

/**
 * Adds neighbours as hosts, as their plan showed (see `neighbours.ts`), and
 * shows the reloaded workspace; returns the report. Errors propagate.
 */
export async function addNeighbours(
  workspace: WorkspaceRoot,
  folder: string,
  devices: NewHost[],
  shown: string,
): Promise<AddReport> {
  return apply(await writeNeighbours(workspace, folder, devices, shown));
}

/** Opens a job tab running a Python script for `target`'s hosts. */
export function openScript(target: JobTarget, label: string) {
  openNewJob("script", target, label);
}

/** Opens a job tab sending a local file to `target`'s hosts. */
export function openSendFile(target: JobTarget, label: string) {
  openNewJob("file", target, label);
}

/** Opens a job tab fetching a file from each of `target`'s hosts. */
export function openFetchFile(target: JobTarget, label: string) {
  openNewJob("fetch", target, label);
}

/** Opens a job tab backing up the configs of `target`'s hosts. */
export function openBackup(target: JobTarget, label: string) {
  openNewJob("backup", target, label);
}

/** What a job tab calls `target` (a folder, a saved filter, a host). */
export function jobTargetLabel(target: JobTarget): string {
  const workspace = inventory.workspace;
  if (target.kind === "folder") {
    if (target.path === "") return workspace?.tree.name ?? "the workspace";
    return target.path.split("/").pop() ?? target.path;
  }
  if (target.kind === "filter") return `the hosts of ${target.name}`;
  if (target.ids.length === 1) {
    const host = workspace ? api.findHost(workspace.tree, target.ids[0]) : null;
    return host?.name ?? target.ids[0];
  }
  // A saved job that is gone (#532): which hosts it had is not known.
  if (target.ids.length === 0) return "its own hosts";
  return `${target.ids.length} hosts`;
}

/**
 * Saves `step` on `target` as the job `name` in the workspace (a new one;
 * see `renameJob`); rejects with why not.
 */
export async function saveJobAs(
  workspace: WorkspaceRoot,
  name: string,
  step: JobStep,
  target: JobTarget,
  settings: JobSettings = {},
) {
  apply(await api.saveJob(workspace, null, { name, step, target, settings }));
}

/** Asks for a new name for the saved job `job`. */
export function renameJob(job: SavedJob) {
  const workspace = workspaceHere();
  const shown = $state.snapshot(job) as SavedJob;
  inventory.dialog = {
    title: "Rename saved job",
    fields: [{ name: "name", label: "Name", value: job.name }],
    confirm: "Rename",
    onconfirm: ({ name }) =>
      inDialog(async () => {
        const renamed = (shown: SavedJob) =>
          api.saveJob(workspace, shown, {
            name,
            step: shown.step,
            target: shown.target,
            settings: shown.settings ?? {},
          });
        // Only the name is the user's: the rest is as it is on disk by now.
        const edited = await renamed(shown).catch((refused: unknown) => {
          if (!(refused instanceof api.ChangedOnDisk) || !refused.now)
            throw refused;
          return renamed(refused.now as SavedJob);
        });
        schedulesChanged(apply(edited));
      }),
  };
}

/** Asks before deleting the saved job `job` from the workspace. */
export function removeJob(job: SavedJob) {
  const workspace = workspaceHere();
  const shown = $state.snapshot(job) as SavedJob;
  inventory.dialog = {
    title: "Delete saved job",
    message: `Delete the saved job ${shown.name} from the workspace? Its past runs stay; its schedules on this computer are removed.`,
    fields: [],
    confirm: "Delete",
    danger: true,
    onconfirm: () =>
      inDialog(async () => {
        schedulesChanged(apply(await api.deleteJob(workspace, shown)));
      }),
  };
}

/**
 * Plans the saved job `name` and opens a job tab at its pre-flight
 * (or the variables it still needs). Rejects, saying what is gone, if its
 * step or target no longer exists. One that sends a file of this computer, or
 * writes files on it, is asked about first unless that is approved (#686).
 */
export async function runSavedJob(name: string) {
  const workspace = workspaceHere();
  const kind = inventory.workspace?.saved_jobs.find((job) => job.name === name)
    ?.step.kind;
  if (kind === "sendFile" || kind === "fetchFile") {
    const asked = keyMark();
    const question = await savedJobQuestion(workspace, name);
    if (question) {
      askAboutFileJob(workspace, question, asked);
      return;
    }
  }
  await planAndOpen(workspace, name);
}

/** What `target` is, by its whole path: a folder's last name or a host's
 * display name could be another's, and this is what a yes covers. */
function wholeTarget(target: JobTarget): string {
  if (target.kind === "filter") return `the saved filter ${target.name}`;
  if (target.kind === "hosts") return target.ids.join(", ");
  return target.path === ""
    ? "the whole workspace"
    : `the folder ${target.path}`;
}

/** Shows what a saved job does with files of this computer; planned once the
 * user says it may. */
function askAboutFileJob(
  workspace: WorkspaceRoot,
  question: FileJobQuestion,
  asked: number,
) {
  const sends = question.action === "send";
  inventory.dialog = {
    title: sends
      ? "Let this job send a file of this computer?"
      : "Let this job write files on this computer?",
    message:
      `The saved job ${visible(question.job)} is part of the workspace, which others may have written. ` +
      "This is what it does. Your yes covers exactly this, on this computer, also for a schedule and the command line; it is kept in Settings, under Approvals.",
    list: [
      `${sends ? "Reads the file" : "Writes into the folder"} ${visible(question.local)}`,
      sends
        ? `Sends it to ${question.remote === "" ? "the file folder of each platform" : visible(question.remote)}`
        : `Fetches ${visible(question.remote)} from each host`,
      `Hosts: ${visible(wholeTarget(question.target))}`,
      question.overwrite
        ? "Replaces a file of that name"
        : "Replaces no file already there",
    ],
    fields: [],
    confirm: "Approve and go on",
    asked,
    onconfirm: () =>
      inDialog(async () => {
        await approveSavedJob(workspace, question);
        approvalsChanged();
        await planAndOpen(workspace, question.job);
      }),
  };
}

async function planAndOpen(workspace: WorkspaceRoot, name: string) {
  const { target, plan } = await planSavedJob(workspace, name);
  openJob(target, jobTargetLabel(target), plan, workspace);
}

/** Opens the config history of the host `id` in its tab (one per host). */
export function openConfigHistory(id: string) {
  openView("configs", id);
}

/** The line a config history opens at (`openConfigAt`), until it does. */
export const configAt = $state<{
  current: { host: string; version: string; line: number } | null;
}>({ current: null });

/** Opens the config history of `host` at a line of the text of `version`. */
export function openConfigAt(host: string, version: string, line: number) {
  configAt.current = { host, version, line };
  openView("configs", host);
}

/** Opens the Files tab of the host `id` (or brings it forward, #103). */
export function openFiles(id: string) {
  openView("files", id);
}

/** Opens the port forwards of the host `id` in a tab of their own, without
 * a terminal (or brings it forward, #126). */
export function openForwards(id: string) {
  openView("forwards", id);
}

/** Opens the CSV import tab (or brings it forward) with `folder` as its
 * target. */
export function openCsvImport(folder: string) {
  inventory.csvImport = folder;
  openView("csv-import");
}

/**
 * Imports the CSV file read last (see `api.importCsv`) and shows the
 * reloaded workspace; returns the report. Errors propagate.
 */
export async function runCsvImport(
  workspace: WorkspaceRoot,
  mapping: api.ColumnTarget[],
  target: string,
  splitPort: boolean,
  profiles: api.ProfileChoice[],
  replace: string[],
): Promise<api.ImportReport> {
  return apply(
    await api.importCsv(
      workspace,
      mapping,
      target,
      splitPort,
      profiles,
      replace,
    ),
  );
}

/**
 * Fills in what the preview of the "Fill in from devices" run `run`
 * showed (see `api.applyEnrich`) and shows the reloaded workspace; returns
 * the report. Errors propagate.
 */
export async function applyEnrich(
  workspace: WorkspaceRoot,
  run: string,
  replace: string[],
): Promise<api.EnrichReport> {
  return apply(await api.applyEnrich(workspace, run, replace));
}

/** Opens the Nornir import tab (or brings it forward) with `folder` as
 * its target. */
export function openNornirImport(folder: string) {
  inventory.nornirImport = folder;
  openView("nornir-import");
}

/** Opens the SSH config import tab (or brings it forward) with `folder`
 * as its target. */
export function openSshConfigImport(folder: string) {
  inventory.sshConfigImport = folder;
  openView("ssh-config-import");
}

/** The tools whose sessions can be imported, and their tabs. */
export type SessionTool = "securecrt" | "mobaxterm" | "putty";

/** Opens the tab importing `tool`'s sessions (or brings it forward) with
 * `folder` as its target. */
export function openSessionImport(tool: SessionTool, folder: string) {
  inventory.sessionImport[tool] = folder;
  openView(`${tool}-import`);
}

/**
 * Runs the import of `tool`'s sessions that its last read showed (see
 * `api.importSessions`) and shows the reloaded workspace; returns the
 * report. Errors propagate.
 */
export async function runSessionImport(
  workspace: WorkspaceRoot,
  tool: SessionTool,
  target: string,
  profiles: api.ProfileChoice[],
  replace: string[],
): Promise<api.ImportReport> {
  return apply(
    await api.importSessions(workspace, tool, target, profiles, replace),
  );
}

/**
 * Runs the SSH config import the last preview showed (see
 * `api.importSshConfig`) and shows the reloaded workspace; returns the
 * report. Errors propagate.
 */
export async function runSshConfigImport(
  workspace: WorkspaceRoot,
  profiles: api.ProfileChoice[],
  replace: string[],
): Promise<api.ImportReport> {
  return apply(await api.importSshConfig(workspace, profiles, replace));
}

/**
 * Runs the Nornir import the last preview showed (see
 * `api.importNornir`) and shows the reloaded workspace; returns the report.
 * Errors propagate.
 */
export async function runNornirImport(
  workspace: WorkspaceRoot,
  replace: string[],
): Promise<api.ImportReport> {
  return apply(await api.importNornir(workspace, replace));
}

export function setWorkspace(workspace: WorkspaceView | null) {
  inventory.workspace = workspace;
  select(null);
  inventory.expanded = {};
  expandedBeforeFilter = null;
  inventory.editError = null;
  inventory.moveReport = null;
  inventory.exportNotice = null;
  inventory.activeFilter = null;
  inventory.query = "";
  inventory.filterView = null;
  inventory.csvImport = null;
  inventory.nornirImport = null;
  inventory.sshConfigImport = null;
  inventory.sessionImport = {};
}

// Under a filter, the selected item (one just created, say, or edited out
// of the filter) stays in view with its folders, so it never vanishes
// while the side panel shows it.

/** Whether the tree shows the host `id` under the active filter. */
export function hostShown(id: string): boolean {
  const view = inventory.filterView;
  if (!view || view.hosts.has(id)) return true;
  return isHostSelected(id);
}

/** Whether the tree shows the folder at `path` under the active filter. */
export function folderShown(path: string): boolean {
  const view = inventory.filterView;
  if (!view || view.folders.has(path)) return true;
  const selected = inventory.selected;
  const at = selected
    ? [selected.kind === "host" ? selected.id : selected.path]
    : inventory.several;
  return at.some((each) => each === path || each.startsWith(`${path}/`));
}

/** Where a Shift+click selects from: the host clicked last without Shift. */
let anchor: string | null = null;

/** Selects `item` alone, or nothing; ends a selection of several. */
export function select(item: Item | null) {
  inventory.selected = item;
  inventory.several = [];
  anchor = item?.kind === "host" ? item.id : null;
}

/** Ends a selection of several (or one): nothing is selected. */
export function clearSelection() {
  select(null);
}

/** Selects the hosts `ids`: alone if one, as several if more. */
function selectHosts(ids: string[]) {
  if (ids.length >= 2) {
    inventory.selected = null;
    inventory.several = ids;
  } else {
    inventory.several = [];
    inventory.selected = ids.length === 1 ? { kind: "host", id: ids[0] } : null;
  }
}

/** The hosts selected, by id: several, the one selected, or none. */
export function selectedHostIds(): string[] {
  const selected = inventory.selected;
  if (selected?.kind === "host") return [selected.id];
  return inventory.several;
}

/** `inventory.several` as a set, made again when it is replaced (it is
 * never changed in place): asked for every row of the tree, a search of
 * the list each time made a large selection slow (#146). */
let severalSet = { of: null as string[] | null, ids: new Set<string>() };

/** Whether the host `id` is selected, alone or among several. */
export function isHostSelected(id: string): boolean {
  const selected = inventory.selected;
  if (selected) return selected.kind === "host" && selected.id === id;
  const several = inventory.several;
  if (several.length === 0) return false;
  if (severalSet.of !== several) {
    severalSet = { of: several, ids: new Set(several) };
  }
  return severalSet.ids.has(id);
}

/**
 * The hosts of `folder` the tree shows, in its order (folders first, then
 * hosts): with `shown`, only in open folders and as the active filter
 * shows them; otherwise all of them.
 */
function hostsInTreeOrder(folder: Folder, shown: boolean): string[] {
  const inside = folder.folders
    .filter(
      (child) =>
        !shown || (folderShown(child.path) && inventory.expanded[child.path]),
    )
    .flatMap((child) => hostsInTreeOrder(child, shown));
  const own = folder.hosts
    .map((host) => host.id)
    .filter((id) => !shown || hostShown(id));
  return [...inside, ...own];
}

/** `ids` in the order the tree shows them (a job's hosts go in it). */
export function inTreeOrder(ids: string[]): string[] {
  const tree = inventory.workspace?.tree;
  if (!tree) return ids;
  const wanted = new Set(ids);
  return hostsInTreeOrder(tree, false).filter((id) => wanted.has(id));
}

/**
 * A click on the host row `id`: alone selects it; with `toggle` (Ctrl) it
 * joins the selection or leaves it; with `range` (Shift) the hosts the
 * tree shows from the last one clicked to this one are selected.
 */
export function clickHost(
  id: string,
  { toggle, range }: { toggle: boolean; range: boolean },
) {
  if (range && anchor !== null) {
    const shown = inventory.workspace
      ? hostsInTreeOrder(inventory.workspace.tree, true)
      : [];
    const from = shown.indexOf(anchor);
    const to = shown.indexOf(id);
    if (from !== -1 && to !== -1) {
      selectHosts(shown.slice(Math.min(from, to), Math.max(from, to) + 1));
      return;
    }
  }
  if (toggle) {
    const ids = selectedHostIds();
    selectHosts(
      ids.includes(id) ? ids.filter((each) => each !== id) : [...ids, id],
    );
    anchor = id;
    return;
  }
  select({ kind: "host", id });
}

/** Takes out of a selection of several the hosts `tree` no longer has. */
function keepSelectedIn(tree: Folder) {
  const several = inventory.several;
  if (several.length === 0) return;
  const there = new Set(api.allHosts(tree).map((host) => host.id));
  const left = several.filter((id) => there.has(id));
  if (left.length !== several.length) selectHosts(left);
  if (anchor !== null && !there.has(anchor)) anchor = null;
}

export function selectedHost(): Host | null {
  const { workspace, selected } = inventory;
  if (!workspace || selected?.kind !== "host") return null;
  return api.findHost(workspace.tree, selected.id);
}

export function selectedFolder(): Folder | null {
  const { workspace, selected } = inventory;
  if (!workspace || selected?.kind !== "folder") return null;
  return api.findFolder(workspace.tree, selected.path);
}

/** The role the host `id` shows, if it has one. */
export function hostRole(id: string): Role | null {
  return inventory.workspace?.host_roles[id] ?? null;
}

/** The environment and paste line delay of the host `id`; null if the
 * open workspace has no such host. */
export function hostSafety(id: string): PasteSafety | null {
  return inventory.workspace?.host_safety[id] ?? null;
}

/** The folder new items go into: the selected folder, or the selected host's. */
export function targetFolder(): string {
  const selected = inventory.selected;
  if (selected?.kind === "folder") return selected.path;
  if (selected?.kind === "host") return api.parentPath(selected.id);
  return "";
}

/** Opens the details sheet on `item` (selected, and shown in the tree). */
export function openDetails(item: Item) {
  if (item.kind === "host") revealHost(item.id);
  else {
    reveal(item.path);
    select(item);
  }
  inventory.details = true;
}

/** Expands every folder above `path` (and `path` itself, if `self`). */
export function reveal(path: string, self = false) {
  const names = path.split("/");
  const upTo = self ? names.length : names.length - 1;
  for (let i = 1; i <= upTo; i++) {
    inventory.expanded[names.slice(0, i).join("/")] = true;
  }
}

/** Shows the host `id` in the tree: expands its folders and selects it. */
export function revealHost(id: string) {
  if (!hostShown(id)) {
    viewThrough(null);
    inventory.query = "";
  }
  reveal(id);
  select({ kind: "host", id });
}

/** The saved filter the tree is viewed through, if it still exists. */
function activeSavedFilter() {
  return inventory.workspace?.filters.find(
    (f) => f.name === inventory.activeFilter,
  );
}

/** The conditions that make the tree show what it shows: the saved filter's,
 * and the typed words as a `text` condition. The tree's view and the export
 * both ask the core with these. */
function shownConditions(
  filter: { conditions: unknown[] } | undefined,
  words: string,
) {
  return [
    ...(filter ? $state.snapshot(filter.conditions) : []),
    ...(words ? [{ field: "text", value: words }] : []),
  ] as Parameters<typeof api.applyFilter>[1]["conditions"];
}

/**
 * "Export hosts…" (#148): asks where to save, then has the core write the
 * hosts the tree shows (all of them when nothing is typed or filtered), as
 * CSV in the import's columns or, for a `.json` name, as the inventory.
 */
export async function exportHosts() {
  const workspace = workspaceHere();
  inventory.exportNotice = null;
  try {
    const path = await save({
      title: "Export the hosts shown as",
      defaultPath: "hosts.csv",
      filters: [
        { name: "CSV", extensions: ["csv"] },
        { name: "JSON", extensions: ["json"] },
      ],
    });
    if (path === null) return;
    const saved = await api.exportHostsTo(
      workspace,
      {
        name: "",
        conditions: shownConditions(
          activeSavedFilter(),
          inventory.query.trim(),
        ),
      },
      path,
    );
    const shown = saved.leftOut.slice(0, 8);
    const more = saved.leftOut.length - shown.length;
    const left = shown.length
      ? ` Left out: ${shown.join("; ")}${more > 0 ? `; and ${more} more` : ""}.`
      : "";
    inventory.exportNotice = `Saved ${saved.hosts} ${saved.hosts === 1 ? "host" : "hosts"} to ${path}.${left}`;
  } catch (error) {
    inventory.editError = String(error);
  }
}

/** Views the tree through the saved filter `name`, or no saved filter
 * (null: everything, or what the typed words show). */
export function viewThrough(name: string | null) {
  inventory.activeFilter = name;
  if (name === null && !inventory.query.trim()) inventory.filterView = null;
}

/** The folders that were open before a filter opened those it shows: put
 * back as they were when the filter is cleared (#146). */
let expandedBeforeFilter: Record<string, boolean> | null = null;

/**
 * Keeps the view of the active filter and the typed words up to date as the
 * workspace changes (the core matches both: the words as a `text`
 * condition), and expands the folders they show when they change; words
 * typed while a match is with the core wait for it, the last of them
 * matched then. Clearing the filter puts the folders back as they were
 * before it, the selected item kept in view. Call during component setup.
 */
export function trackFilterView() {
  let expandedFor: string | null = null;
  let lastWords = "";
  $effect(() => {
    const name = inventory.activeFilter;
    const words = inventory.query.trim();
    const filter = inventory.workspace?.filters.find((f) => f.name === name);
    if (name !== null && !filter) {
      // Deleted or renamed outside the app.
      inventory.activeFilter = null;
    }
    const conditions = shownConditions(filter, words);
    const typed = words !== lastWords;
    lastWords = words;
    if (conditions.length === 0) {
      inventory.filterView = null;
      expandedFor = null;
      untrack(restoreExpanded);
      return;
    }
    untrack(() => {
      expandedBeforeFilter ??= { ...inventory.expanded };
    });
    const shown = `${filter?.name ?? ""}|${words}`;
    const workspace = inventory.workspace?.root ?? NO_WORKSPACE;
    let stale = false;
    const match = () => {
      matching = true;
      api
        .applyFilter(workspace, { name: filter?.name ?? "", conditions })
        .then((view: FilterView) => {
          if (stale) return;
          inventory.filterView = {
            hosts: new Set(view.hosts),
            folders: new Set(view.folders),
          };
          if (expandedFor !== shown) {
            expandedFor = shown;
            for (const path of view.folders) inventory.expanded[path] = true;
          }
        })
        .catch((error) => {
          if (!stale) inventory.editError = String(error);
        })
        .finally(() => {
          matching = false;
          const next = waiting;
          waiting = null;
          next?.();
        });
    };
    // Words typed while the core is still matching earlier ones wait for
    // it, and only the last of them are matched then: on a large workspace
    // a match is not asked for every key of a word, and on a small one,
    // whose matches return at once, nothing waits (#146). A saved filter
    // applied, or the workspace changed under the same words, is matched
    // at once.
    if (typed && words && matching) waiting = match;
    else match();
    return () => {
      stale = true;
      if (waiting === match) waiting = null;
    };
  });
}

/** A match of the filter view is with the core (`trackFilterView`). */
let matching = false;
/** The match to ask for once that one returns: the words typed since. */
let waiting: (() => void) | null = null;

/** Puts back the folders open before the filter, with the selected item's
 * folders opened so that it stays in view. */
function restoreExpanded() {
  if (!expandedBeforeFilter) return;
  inventory.expanded = expandedBeforeFilter;
  expandedBeforeFilter = null;
  const selected = inventory.selected;
  if (selected) reveal(itemPath(selected));
  for (const id of inventory.several) reveal(id);
}

/** How a search or filter field is called on screen. */
export function fieldLabel(field: string): string {
  if (field.startsWith("custom.")) return field.slice("custom.".length);
  const known = FILTER_FIELDS.find(([key]) => key === field);
  return known ? known[1] : field;
}

/** The fields a filter can test, besides custom ones. */
const FILTER_FIELDS: [string, string][] = [
  ["tag", "Tag"],
  ["role", "Role"],
  ["name", "Name"],
  ["address", "Management address"],
  ["platform", "Platform"],
  ...api.HOST_TEXT_FIELDS.map(([key, label]): [string, string] => [key, label]),
  ["description", "Description"],
  ["text", "Any field (search words)"],
];

/**
 * Asks for a filter of one condition, saves it and views the tree through
 * it; with `words` (the filter field's), it starts as those words in any
 * field, and the field is cleared once saved.
 */
export function newFilter(words = "") {
  const workspace = workspaceHere();
  const tree = inventory.workspace?.tree;
  if (!tree) return;
  /** The saved filters as the user knows them: a new one of the same name
   * replaces that. */
  let listed = $state.snapshot(inventory.workspace?.filters ?? []);
  const custom = [
    ...new Set(
      api.allHosts(tree).flatMap((host) => host.custom.map((f) => f.key)),
    ),
  ].sort();
  const options = [
    ...FILTER_FIELDS,
    ...custom.map((key): [string, string] => [
      `custom.${key}`,
      `${key} (custom)`,
    ]),
  ].map(([value, label]) => ({ value, label }));
  inventory.dialog = {
    title: "Save filter",
    message: "A filter shows the hosts that meet its condition.",
    fields: [
      { name: "filter-name", label: "Name", value: "" },
      {
        name: "field",
        label: "Field",
        value: words ? "text" : options[0].value,
        options,
      },
      {
        name: "match",
        label: "Compare as",
        value: "glob",
        options: FILTER_MATCHES,
      },
      {
        name: "value",
        label: "Value",
        value: words,
        multiline: true,
        hint: "One value per line: a host meeting any of them matches. Equals ignores case; * stands for any text. An address prefix is 10.20.0.0/16 or 2001:db8::/32, a range 10.0.0.10-10.0.0.50.",
      },
      {
        name: "negate",
        label: "Not: show the hosts that do not match",
        value: "false",
        checkbox: true,
      },
    ],
    confirm: "Save",
    onconfirm: async (values) => {
      const made = filterCondition(values);
      if ("error" in made) return made.error;
      return inDialog(async () => {
        const name = values["filter-name"].trim();
        const called = (filter: SavedFilter) => api.sameName(filter.name, name);
        try {
          apply(
            await api.saveFilter(workspace, listed.find(called) ?? null, {
              name,
              conditions: [made.condition],
            }),
          );
        } catch (refused) {
          if (!(refused instanceof api.ChangedOnDisk)) throw refused;
          const now = refused.now as SavedFilter | null;
          listed = listed.filter((filter) => !called(filter));
          if (now) listed.push(now);
          throw `${refused}. Save again to ${now ? "replace" : "add"} it.`;
        }
        const saved = inventory.workspace?.filters.find(called);
        if (saved) {
          if (words) inventory.query = "";
          viewThrough(saved.name);
        }
      });
    },
  };
}

/** Asks before deleting the saved filter `name` from the workspace. */
export function removeFilter(name: string) {
  const workspace = workspaceHere();
  const filter = inventory.workspace?.filters.find((f) => f.name === name);
  if (!filter) return;
  const shown = $state.snapshot(filter);
  inventory.dialog = {
    title: "Delete filter",
    message: `Delete the saved filter ${name}? Its hosts are not touched.`,
    fields: [],
    confirm: "Delete",
    danger: true,
    onconfirm: () =>
      inDialog(async () => {
        apply(await api.deleteFilter(workspace, shown));
        if (inventory.activeFilter === name) viewThrough(null);
      }),
  };
}

/** Saves a highlight rule (in place of `shown`); rejects with why not. */
export async function saveHighlightRule(
  workspace: WorkspaceRoot,
  shown: api.HighlightRule | null,
  rule: api.HighlightRule,
) {
  apply(await api.saveHighlightRule(workspace, shown, rule));
}

/** Deletes a workspace highlight rule, or resets a built-in one. */
export async function deleteHighlightRule(
  workspace: WorkspaceRoot,
  shown: api.HighlightRule,
) {
  apply(await api.deleteHighlightRule(workspace, shown));
}

/** Saves a rule for configurations (in place of `shown`); rejects with why
 * not. */
export async function saveCheckRule(
  workspace: WorkspaceRoot,
  shown: CheckRule | null,
  rule: CheckRule,
) {
  apply(await writeCheckRule(workspace, shown, rule));
}

/** Asks before deleting the rule `shown`. */
export function removeCheckRule(shown: CheckRule) {
  const workspace = workspaceHere();
  const exceptions = shown.exceptions.length;
  const also =
    exceptions === 0
      ? ""
      : exceptions === 1
        ? " Its exception goes with it."
        : ` Its ${exceptions} exceptions go with it.`;
  inventory.dialog = {
    title: "Delete rule",
    message: `Delete the rule ${shown.name}?${also} The backups are not touched.`,
    fields: [],
    confirm: "Delete",
    danger: true,
    onconfirm: () =>
      inDialog(async () => {
        apply(await deleteCheckRule(workspace, shown));
      }),
  };
}

/**
 * Saves a platform definition (in place of `shown`; `opened` is the one the
 * form was filled from); rejects with why not. The result: whether that
 * approved it on this computer (#212).
 */
export async function savePlatform(
  workspace: WorkspaceRoot,
  opened: api.PlatformDefinition | null,
  shown: api.PlatformDefinition | null,
  definition: api.PlatformDefinition,
): Promise<api.SavedPlatform> {
  const edited = await api.savePlatform(workspace, opened, shown, definition);
  apply(edited);
  return edited.result;
}

/** Deletes a workspace platform definition, or resets a built-in one. */
export async function deletePlatform(
  workspace: WorkspaceRoot,
  shown: api.PlatformDefinition,
) {
  apply(await api.deletePlatform(workspace, shown));
}

/**
 * The definition a platform setting of `text` finds (by name or other
 * name, ignoring case; `usable` false when it has a bad pattern), as the
 * core listed it in `platform_names`; null if none.
 */
export function platformDefinition(
  text: string,
): { definition: string; usable: boolean } | null {
  const names = inventory.workspace?.platform_names ?? {};
  return names[text.trim().toLowerCase()] ?? null;
}

/** Saves a snippet (in place of `shown`) and returns it as the file holds it;
 * rejects with why not. */
export async function saveSnippet(
  workspace: WorkspaceRoot,
  shown: api.Snippet | null,
  snippet: api.Snippet,
): Promise<api.Snippet> {
  return apply(await api.saveSnippet(workspace, shown, snippet));
}

/** Asks before deleting `snippet` from the workspace. */
export function removeSnippet(snippet: api.Snippet) {
  const workspace = workspaceHere();
  const shown = $state.snapshot(snippet);
  inventory.dialog = {
    title: "Delete snippet",
    message: `Delete the snippet ${shown.name} from the workspace?`,
    fields: [],
    confirm: "Delete",
    danger: true,
    onconfirm: () =>
      inDialog(async () => {
        apply(await api.deleteSnippet(workspace, shown));
      }),
  };
}

function itemPath(item: Item) {
  return item.kind === "host" ? item.id : item.path;
}

function itemName(item: Item) {
  const path = itemPath(item);
  const host =
    item.kind === "host" && inventory.workspace
      ? api.findHost(inventory.workspace.tree, item.id)
      : null;
  return host?.name ?? path.slice(path.lastIndexOf("/") + 1);
}

/**
 * Shows `workspace` unless a newer view is already shown (a reload from
 * disk can overtake an edit's answer, and already includes the edit), or
 * another workspace is: the answer to an edit of the one left behind (#518).
 * Returns whether it is shown.
 */
function adopt(workspace: WorkspaceView): boolean {
  const shown = inventory.workspace;
  if (shown && shown.root !== workspace.root) return false;
  if (shown && workspace.revision < shown.revision) return false;
  inventory.workspace = workspace;
  keepSelectedIn(workspace.tree);
  return true;
}

/** Applies an edit's answer; returns its result. Errors propagate. */
function apply<T>(edited: Edited<T>): T {
  adopt(edited.workspace);
  inventory.editError = null;
  return edited.result;
}

/**
 * Shows the workspace as reloaded after files changed outside the app.
 * The selection and expanded folders stay; a selected item that no longer
 * exists is deselected (a host of several leaves them, in `adopt`). Open
 * sessions are not touched.
 */
export function workspaceChanged(workspace: WorkspaceView) {
  // A late notice about a workspace no longer open, or an outdated one.
  if (inventory.workspace?.root !== workspace.root || !adopt(workspace)) {
    return;
  }
  const selected = inventory.selected;
  if (
    selected &&
    !(selected.kind === "host"
      ? api.findHost(workspace.tree, selected.id)
      : api.findFolder(workspace.tree, selected.path))
  ) {
    inventory.selected = null;
  }
}

/** The edits [`inDialog`] and [`attempt`] run now. */
const attempts = new Set<Promise<void>>();
let failed = 0;
/** Why the last one outside a dialog failed, and `failed` then. */
let failedWhy = { at: 0, why: "" };

/** Runs a dialog's edit and answers why it failed, or null: the dialog shows
 * it, or `editError` if that was closed meanwhile. */
async function inDialog(edit: () => Promise<void>): Promise<string | null> {
  const run = edit();
  attempts.add(run);
  try {
    await run;
    return null;
  } catch (error) {
    failed += 1;
    return String(error);
  } finally {
    attempts.delete(run);
  }
}

/** Runs an edit outside a dialog, showing a failure as `editError`. */
async function attempt(edit: () => Promise<void>) {
  const error = await inDialog(edit);
  if (error === null) return;
  inventory.editError = error;
  failedWhy = { at: failed, why: error };
}

/** How many edits have failed so far, each shown in its dialog or as
 * `editError`. The main window, being closed, stays open for one that fails while
 * it waits. */
export const failedEdits = () => failed;

/** Why the last one outside a dialog failed, if one did since `before` of them
 * had (`failedEdits`); also once a later edit that worked cleared
 * `inventory.editError`. */
export const failedEditReason = (before: number): string | null =>
  failedWhy.at > before ? failedWhy.why : null;

/** Ends with the edits made so far, those that wait for another one too. */
export const editsEnded = (): Promise<unknown> =>
  Promise.allSettled([hostSavesDone(), ...attempts]);

/** [`attempt`] and [`inDialog`] for an edit queued with the host saves. */
const attemptQueued = (edit: () => Promise<void>) =>
  queueSave(() => attempt(edit));
const inDialogQueued = (edit: () => Promise<void>) =>
  queueSave(() => inDialog(edit));

/** Something at `from` now lives at `to`: keep the selection and expansion. */
function moved(from: string, to: string) {
  if (from === to) return;
  const rebase = (path: string) =>
    path === from
      ? to
      : path.startsWith(`${from}/`)
        ? to + path.slice(from.length)
        : null;
  const selected = inventory.selected;
  if (selected) {
    const path = rebase(itemPath(selected));
    if (path !== null) {
      inventory.selected =
        selected.kind === "host"
          ? { kind: "host", id: path }
          : { kind: "folder", path };
    }
  }
  if (inventory.several.length > 0) {
    inventory.several = inventory.several.map((id) => rebase(id) ?? id);
  }
  const expanded: Record<string, boolean> = {};
  for (const [path, open] of Object.entries(inventory.expanded)) {
    expanded[rebase(path) ?? path] = open;
  }
  inventory.expanded = expanded;
  if (expandedBeforeFilter) {
    const before: Record<string, boolean> = {};
    for (const [path, open] of Object.entries(expandedBeforeFilter)) {
      before[rebase(path) ?? path] = open;
    }
    expandedBeforeFilter = before;
  }
  reveal(to);
}

export function newFolder(parent: string) {
  const workspace = workspaceHere();
  inventory.dialog = {
    title: "New folder",
    message: parent ? `In ${parent}` : "At the top of the workspace",
    fields: [{ name: "name", label: "Name", value: "" }],
    confirm: "Create",
    onconfirm: ({ name }) =>
      inDialog(async () => {
        const path = apply(await api.createFolder(workspace, parent, name));
        reveal(path);
        select({ kind: "folder", path });
      }),
  };
}

export function newHost(folder: string) {
  const workspace = workspaceHere();
  inventory.dialog = {
    title: "New host",
    message: folder ? `In ${folder}` : "At the top of the workspace",
    fields: [
      { name: "name", label: "Name", value: "" },
      { name: "address", label: "Management address", value: "" },
    ],
    hostIn: folder,
    confirm: "Create",
    onconfirm: ({ name, address }) =>
      inDialog(async () => {
        const id = apply(
          await api.createHost(workspace, folder, name, address),
        );
        reveal(id);
        select({ kind: "host", id });
      }),
  };
}

/** "Save as host…" on a quick connection (#132): a host in `folder` with
 * what the session used. No username, password or key goes into it: the
 * host logs in through a credential profile, chosen as for any host.
 * `through`: the workspace the session's jump host is in, if it has one. */
export function saveQuickHost(
  folder: string,
  suggested: string,
  quick: Parameters<typeof api.saveQuickHost>[3],
  through: WorkspaceRoot | null,
) {
  const workspace = through ?? workspaceHere();
  inventory.dialog = {
    title: "Save as host",
    message:
      (folder ? `In ${folder}. ` : "At the top of the workspace. ") +
      "The host keeps the address, port, jump host, legacy crypto and " +
      "terminal type; no password is stored. Pick a credential profile for " +
      "it afterwards.",
    fields: [
      { name: "name", label: "Name", value: suggested },
      { name: "address", label: "Management address", value: quick.address },
    ],
    hostIn: folder,
    confirm: "Save",
    onconfirm: ({ name, address }) =>
      inDialog(async () => {
        const id = apply(
          await api.saveQuickHost(workspace, folder, name, {
            ...quick,
            address,
          }),
        );
        reveal(id);
        select({ kind: "host", id });
      }),
  };
}

/** Takes in a rename or move: the workspace, what follows the hosts that
 * moved, and the report of what did not. */
function relocated(from: string, relocation: api.Relocated<string>) {
  const to = apply(relocation);
  const root = relocation.workspace.root;
  const shown = inventory.workspace?.root === root;
  if (shown) moved(from, to);
  tellMoved(relocation);
  if (shown) reportMove(relocation, to);
}

function tellMoved({ moved, workspace }: api.Relocated<unknown>) {
  if (moved.length === 0) return;
  for (const listener of hostsMovedListeners) listener(moved, workspace.root);
}

function reportMove(relocation: api.Relocated<unknown>, item: string) {
  const { left, notRewritten } = relocation;
  inventory.moveReport =
    left.length > 0 || notRewritten.length > 0
      ? { item, left, notRewritten }
      : null;
}

async function renameItem(workspace: WorkspaceRoot, item: Item, name: string) {
  relocated(
    itemPath(item),
    item.kind === "host"
      ? await api.renameHost(workspace, item.id, name)
      : await api.renameFolder(workspace, item.path, name),
  );
}

async function moveItem(workspace: WorkspaceRoot, item: Item, folder: string) {
  relocated(
    itemPath(item),
    item.kind === "host"
      ? await api.moveHost(workspace, item.id, folder)
      : await api.moveFolder(workspace, item.path, folder),
  );
}

/** Renames without a dialog (from the side panel). */
export function renameTo(workspace: WorkspaceRoot, item: Item, name: string) {
  return attemptQueued(() => renameItem(workspace, item, name));
}

export function rename(item: Item) {
  const workspace = workspaceHere();
  inventory.dialog = {
    title: item.kind === "host" ? "Rename host" : "Rename folder",
    fields: [{ name: "name", label: "Name", value: itemName(item) }],
    confirm: "Rename",
    onconfirm: ({ name }) =>
      inDialogQueued(() => renameItem(workspace, item, name)),
  };
}

/** Moves an item into a folder (drag and drop, or the move dialog). */
export function moveInto(item: Item, folder: string) {
  const workspace = workspaceHere();
  return attemptQueued(() => moveItem(workspace, item, folder));
}

/** Whether `item` may be dropped into the folder at `folder`. */
export function canMoveInto(item: Item, folder: string) {
  const path = itemPath(item);
  if (api.parentPath(path) === folder) return false;
  return (
    item.kind === "host" ||
    (item.path !== "" && folder !== path && !folder.startsWith(`${path}/`))
  );
}

/** The folders of `tree` to choose from, the root first. */
const folderOptions = (tree: Folder) =>
  api.allFolders(tree).map(({ path }) => ({
    value: path,
    label: path === "" ? `${tree.name} (top)` : path,
  }));

export function move(item: Item) {
  const workspace = workspaceHere();
  const tree = inventory.workspace?.tree;
  if (!tree) return;
  const options = folderOptions(tree).filter(({ value }) =>
    canMoveInto(item, value),
  );
  if (options.length === 0) {
    inventory.editError = `There is no other folder to move ${itemName(item)} to.`;
    return;
  }
  inventory.dialog = {
    title: `Move ${itemName(item)}`,
    fields: [
      { name: "folder", label: "To folder", value: options[0].value, options },
    ],
    confirm: "Move",
    onconfirm: ({ folder }) =>
      inDialogQueued(() => moveItem(workspace, item, folder)),
  };
}

function afterDelete(workspace: WorkspaceRoot, path: string) {
  const gone = (at: string) => at === path || at.startsWith(`${path}/`);
  const selected = inventory.selected;
  if (selected && gone(itemPath(selected))) inventory.selected = null;
  tellDeleted(gone, workspace);
}

function tellDeleted(gone: (id: string) => boolean, workspace: WorkspaceRoot) {
  for (const listener of hostsDeletedListeners) listener(gone, workspace);
}

/** Where what is deleted goes, said in each question before a delete. */
const WHERE_DELETED_GOES =
  "It goes to the recycle bin where that is possible; otherwise it cannot be brought back.";

/** What `find` gives of the open workspace, to delete it as it was shown;
 * null: nothing. The user's own saves still on their way count as shown:
 * they are written before the delete. */
function asShown<T>(find: (tree: Folder) => T | null): Promise<T> | null {
  const workspace = workspaceHere();
  const look = () => {
    const here = inventory.workspace;
    if (!here || here.root !== workspace) return null;
    return $state.snapshot(find(here.tree)) as T | null;
  };
  const now = look();
  return now && hostSavesDone().then(() => look() ?? now);
}

export function remove(item: Item) {
  const workspace = workspaceHere();
  const name = itemName(item);
  if (item.kind === "host") {
    const shown = asShown((tree) => api.findHost(tree, item.id) ?? null);
    if (!shown) return;
    inventory.dialog = {
      title: "Delete host",
      message: `Delete ${name} and its file ${item.id}? ${WHERE_DELETED_GOES}`,
      fields: [],
      confirm: "Delete",
      danger: true,
      onconfirm: () =>
        inDialogQueued(async () => {
          apply(await api.deleteHost(workspace, await shown));
          afterDelete(workspace, item.id);
        }),
    };
    return;
  }
  const shown = asShown((tree) => api.findFolder(tree, item.path) ?? null);
  if (!shown) return;
  const notDeleted = (holds: string) =>
    (inventory.editError = `${name} was not deleted: ${holds}. Delete it again to say that everything in it may go.`);
  /** Deletes the folder, or says what it holds and the question to ask
   * first. */
  const deleted = async (
    confirmed: api.FolderContents | null,
  ): Promise<{ holds: string; question: DialogRequest } | null> => {
    const answer = await api.deleteFolder(workspace, await shown, confirmed);
    if (answer.kind === "deleted") {
      apply({ workspace: answer.workspace, result: null });
      afterDelete(workspace, item.path);
      return null;
    }
    // The window, being closed, stays open for what is said or asked now.
    failed += 1;
    const { contents } = answer;
    const holds = `${confirmed ? "it now holds" : "it holds"} ${answer.holds}`;
    const files = contents.files === 1 ? "1 file" : `${contents.files} files`;
    const question: DialogRequest = {
      title: "Delete folder",
      message: `${name} ${confirmed ? `changed meanwhile: ${holds}` : `holds ${answer.holds}`}. Delete the folder and everything in it? ${WHERE_DELETED_GOES}`,
      fields: [],
      confirm: `Delete ${files}`,
      danger: true,
      onconfirm: () => {
        const dialog = inventory.dialog;
        return inDialogQueued(async () => {
          // It holds something else by now: asked about again.
          const again = await deleted(contents);
          if (!again) return;
          // Closed before it was answered: said, since they agreed to it.
          if (inventory.dialog !== dialog) notDeleted(again.holds);
          // Not on its red button: a second press by reflex was for the
          // question before (#628).
          else thenAsk(dialog, { ...again.question, asked });
        });
      },
    };
    return { holds, question };
  };
  // An empty folder goes at once; one with files in it asks first, hosts or
  // not: the tree does not show them all (#516).
  const asked = keyMark();
  void attemptQueued(async () => {
    const left = await deleted(null);
    if (!left) return;
    // On a slow file server another dialog may be open by now: what is
    // typed there stays.
    if (inventory.dialog) notDeleted(left.holds);
    else inventory.dialog = { ...left.question, asked };
  });
}

// --- Acting on several hosts at once (#147) ---

/** Shows `request` once the dialog `asked` has closed itself (a dialog
 * that answers null closes after it answers, which would close this one).
 * Not if the user closed it before it answered: they left it there. */
function thenAsk(asked: DialogRequest | null, request: DialogRequest) {
  if (inventory.dialog !== asked) return;
  setTimeout(() => (inventory.dialog = request), 0);
}

/** The hosts' names for lists; for one the tree does not have, its id. */
function hostLabels(ids: string[]): string[] {
  const tree = inventory.workspace?.tree;
  const names = new Map(
    tree ? api.allHosts(tree).map(({ id, name }) => [id, name]) : [],
  );
  return ids.map((id) => {
    const name = names.get(id) ?? id;
    return name !== id ? `${name} (${id})` : id;
  });
}

function countOf(count: number): string {
  return count === 1 ? "1 host" : `${count} hosts`;
}

/** Says which hosts an action did not do, in the Hosts view's error. */
function reportFailures(what: string, hosts: api.HostFailure[]) {
  if (hosts.length === 0) return;
  failed += 1;
  inventory.editError =
    `${what} for ${hosts.length} of the hosts: ` +
    hosts.map((each) => `${each.host} (${each.reason})`).join("; ");
}

/** `connectHosts` with what connects a host in a tab: `false` from it says
 * that the host waits for a login. */
export function connectEach(
  selection: api.HostSelection,
  connect: (
    host: api.Host,
    protocol: undefined,
    together: number,
  ) => Promise<boolean | void> | boolean | void,
) {
  // From when the first opens: the questions before it take their time.
  let together: number | undefined;
  return connectHosts(selection, async (id) => {
    const tree = inventory.workspace?.tree;
    const host = tree ? api.findHost(tree, id) : null;
    if (!host) return "gone";
    together ??= Date.now();
    return (await connect(host, undefined, together)) === false
      ? "needs-login"
      : "opened";
  });
}

/**
 * Connects to each host of `selection` in a tab of its own: asks once
 * when there are more than the core's limit, and once more when production
 * hosts are among them (the core counts both). `open` connects one host
 * as a click on it does; nothing joins multi-send by itself.
 */
export async function connectHosts(
  selection: api.HostSelection,
  open: (id: string) => Promise<"opened" | "needs-login" | "gone">,
) {
  const workspace = workspaceHere();
  const dialog = inventory.dialog;
  const asked = keyMark();
  let plan: api.ConnectPlan;
  try {
    plan = await api.connectPlan(workspace, selection);
  } catch (error) {
    inventory.editError = String(error);
    return;
  }
  if (plan.hosts.length === 0) {
    inventory.editError =
      selection.kind === "folder"
        ? "There are no hosts in this folder to connect to."
        : "None of the selected hosts is in the workspace any more.";
    return;
  }
  // An edit made before it can take a while on a slow file server: a dialog
  // opened meanwhile stays, and its next key answers no question here.
  const asks = plan.asksForCount || plan.production.length > 0;
  if (asks && inventory.dialog !== dialog && inventory.dialog) {
    inventory.editError = `Nothing was connected: another question was open when it was time to ask about ${countOf(plan.hosts.length)}. Connect again.`;
    return;
  }
  const go = async () => {
    const needLogin: string[] = [];
    let gone = plan.missing.length;
    for (const id of plan.hosts) {
      // Another workspace opened meanwhile: its hosts of those ids are not
      // the ones asked about (#518).
      const shown = inventory.workspace?.root ?? null;
      if (shown !== workspace) {
        inventory.editError = belongsElsewhere(
          `${hostLabels([id])[0]}, not connected yet,`,
          workspace,
          shown,
        );
        return;
      }
      const outcome = await open(id);
      if (outcome === "needs-login") needLogin.push(id);
      else if (outcome === "gone") gone++;
    }
    const said: string[] = [];
    if (gone > 0) {
      said.push(
        `${countOf(gone)} ${gone === 1 ? "is" : "are"} no longer in the workspace and ${gone === 1 ? "was" : "were"} not opened.`,
      );
    }
    if (needLogin.length > 0) {
      said.push(
        `Not opened, because their credentials must be asked: ${hostLabels(needLogin).join(", ")}. Connect to each on its own.`,
      );
    }
    if (said.length > 0) inventory.editError = said.join(" ");
  };
  /** `first`: nothing was asked before it. */
  const askProduction = (first: boolean) => {
    if (plan.production.length === 0) {
      void go();
      return;
    }
    inventory.dialog = {
      title: "Connect to production hosts",
      message:
        plan.production.length === 1
          ? "1 of the hosts is production:"
          : `${plan.production.length} of the hosts are production:`,
      list: hostLabels(plan.production),
      fields: [],
      confirm: `Connect to ${countOf(plan.hosts.length)}`,
      danger: true,
      asked: first ? asked : undefined,
      onconfirm: async () => {
        void go();
        return null;
      },
    };
  };
  if (!plan.asksForCount) {
    askProduction(true);
    return;
  }
  inventory.dialog = {
    title: `Connect to ${countOf(plan.hosts.length)}`,
    message: `This opens ${plan.hosts.length} sessions, each in a tab of its own. They do not join multi-send.`,
    fields: [],
    confirm: `Open ${plan.hosts.length} tabs`,
    asked,
    onconfirm: async () => {
      if (plan.production.length === 0) {
        void go();
      } else {
        // Production asks again, after this dialog has closed.
        setTimeout(() => askProduction(false), 0);
      }
      return null;
    },
  };
}

/**
 * Writes one setting to each of the hosts `ids`: asks which and what
 * value, then lists the files that will change and asks to confirm.
 */
export function editSettingOf(ids: string[]) {
  const workspace = workspaceHere();
  inventory.dialog = {
    title: `Edit a setting of ${countOf(ids.length)}`,
    fields: [
      {
        name: "setting",
        label: "Setting",
        value: api.SETTING_LABELS[0][0],
        options: api.SETTING_LABELS.map(([value, label]) => ({ value, label })),
      },
      {
        name: "value",
        label: "Value",
        value: "",
        hint: "A number, a name, a choice or on/off, as a host file holds it. Leave blank to remove the setting from each host, which then inherits it.",
      },
    ],
    confirm: "Review the files",
    onconfirm: ({ setting, value }) =>
      inDialog(async () => {
        const asked = inventory.dialog;
        const held = heldSetting(setting);
        if (held) throw new Error(`${held.note}. It cannot be changed here.`);
        const edit: api.SettingEdit = {
          setting: setting as api.ImportSetting,
          value: value.trim() === "" ? null : value.trim(),
        };
        const plan = await api.settingPlan(workspace, ids, edit);
        if (plan.willChange.length === 0) {
          throw new Error(
            "No file would change: every host already has this setting.",
          );
        }
        const label =
          api.SETTING_LABELS.find(([key]) => key === edit.setting)?.[1] ??
          edit.setting;
        const files = plan.willChange.length === 1 ? "file" : "files";
        const untouched = plan.unchanged.length;
        thenAsk(asked, {
          title: `Write ${label} to ${plan.willChange.length} ${files}`,
          message:
            (edit.value === null
              ? `${label} is removed from these files`
              : `${label} is set to ${edit.value} in these files`) +
            (untouched > 0
              ? ` (${countOf(untouched)} already ${untouched === 1 ? "has" : "have"} it or cannot take it, and ${untouched === 1 ? "is" : "are"} left alone):`
              : ":"),
          list: plan.willChange,
          fields: [],
          confirm: `Write ${plan.willChange.length} ${files}`,
          onconfirm: () =>
            inDialogQueued(async () => {
              const written = apply(
                await api.writeSetting(workspace, ids, edit),
              );
              reportFailures(
                "The setting could not be written",
                written.failed,
              );
            }),
        });
      }),
  };
}

/** Moves the hosts `ids` into a folder the user picks. */
export function moveHostsOf(ids: string[]) {
  const workspace = workspaceHere();
  const tree = inventory.workspace?.tree;
  if (!tree) return;
  const options = folderOptions(tree);
  inventory.dialog = {
    title: `Move ${countOf(ids.length)}`,
    fields: [
      { name: "folder", label: "To folder", value: options[0].value, options },
    ],
    confirm: "Move",
    onconfirm: ({ folder }) =>
      inDialogQueued(async () => {
        const selected = selectedHostIds();
        const relocation = await api.moveHosts(workspace, ids, folder);
        apply(relocation);
        const root = relocation.workspace.root;
        const shown = inventory.workspace?.root === root;
        // The selection follows its hosts (taking in the workspace drops the
        // ids it no longer has, so it is put back under the new ones).
        if (shown) {
          const to = new Map(
            relocation.moved.map((host) => [host.from, host.to]),
          );
          // Unless the user selected something else meanwhile.
          const others =
            inventory.selected?.kind === "folder" ||
            selectedHostIds().some((id) => !selected.includes(id));
          if (!others) selectHosts(selected.map((id) => to.get(id) ?? id));
          for (const id of to.values()) reveal(id);
        }
        tellMoved(relocation);
        if (!shown) return;
        reportMove(relocation, folder);
        reportFailures("The move failed", relocation.result);
      }),
  };
}

/** Asks, naming the count, before deleting the hosts `ids`. */
export function removeHostsOf(ids: string[]) {
  const workspace = workspaceHere();
  const count = countOf(ids.length);
  let listed = new Map<string, Host>();
  const shown = asShown((tree) => {
    const before = listed;
    listed = new Map(api.allHosts(tree).map((host) => [host.id, host]));
    // One renamed meanwhile is sent as it was: the core says it is gone.
    return ids.flatMap((id) => listed.get(id) ?? before.get(id) ?? []);
  });
  inventory.dialog = {
    title: `Delete ${count}`,
    message: `Delete ${count}? Each goes to the recycle bin where that is possible; otherwise it cannot be brought back. Their files:`,
    list: hostLabels(ids),
    fields: [],
    confirm: `Delete ${count}`,
    danger: true,
    onconfirm: () =>
      inDialogQueued(async () => {
        const hosts = (await shown) ?? [];
        const answer = apply(await api.deleteHosts(workspace, hosts));
        clearSelection();
        const deleted = new Set(answer.deleted);
        tellDeleted((id) => deleted.has(id), workspace);
        reportFailures("The files could not be deleted", answer.failed);
      }),
  };
}

/** The tree of the workspace at `workspace`, to save `what` of it: throws
 * while another is open, whose host of that id is another device (#518). */
function treeOf(workspace: WorkspaceRoot, what: string): Folder {
  const shown = inventory.workspace;
  if (shown?.root !== workspace)
    throw new Error(belongsElsewhere(what, workspace, shown?.root ?? null));
  return shown.tree;
}

/**
 * Saves some fields of the host `id`, given as values or as a function of
 * the host as last saved; resolves once saved (or failed).
 */
export function saveHost(
  workspace: WorkspaceRoot,
  id: string,
  changes: Partial<Host> | ((current: Host) => Partial<Host>),
) {
  return queueSave(() =>
    attempt(async () => {
      const found = api.findHost(treeOf(workspace, id), id);
      if (!found) throw new Error(`${id} is no longer in the workspace`);
      const current = $state.snapshot(found);
      const changed =
        typeof changes === "function" ? changes(current) : changes;
      apply(await api.saveHost(workspace, current, { ...current, ...changed }));
    }),
  );
}

/** Queues an edit of the host editor with the host saves and answers why it
 * failed, or null. That is no failed edit (`failedEdits`): what was typed is
 * still there unsaved, so closing the window asks about it. */
const orSay = (edit: () => Promise<void>): Promise<string | null> =>
  queueSave(() =>
    edit().then(
      () => null,
      (error) => String(error),
    ),
  );

/**
 * Saves some fields of the host `id` as `saveHost` does, queued with the
 * other saves, but answers why it failed (or null) instead of showing it
 * in the Hosts view: the host editor's Save shows it by its fields. Nothing
 * is saved if `changes` gives null, or throws why not.
 */
export function saveHostOrSay(
  workspace: WorkspaceRoot,
  id: string,
  changes: (current: Host) => Partial<Host> | null,
): Promise<string | null> {
  return orSay(async () => {
    const found = api.findHost(treeOf(workspace, id), id);
    if (!found) throw new Error(`${id} is no longer in the workspace`);
    const current = $state.snapshot(found);
    const changed = changes(current);
    if (changed)
      apply(await api.saveHost(workspace, current, { ...current, ...changed }));
  });
}

/** Renames the host `id`, answering why it failed (or null). */
export function renameHostOrSay(
  workspace: WorkspaceRoot,
  id: string,
  name: string,
) {
  return orSay(() => renameItem(workspace, { kind: "host", id }, name));
}

/** Saves the description of the folder at `path` over `shown`. The answer:
 * whether it was saved, or what is on disk instead of `shown`. */
export async function setFolderDescription(
  workspace: WorkspaceRoot,
  path: string,
  shown: string | null,
  description: string,
): Promise<boolean | api.ChangedOnDisk> {
  let saved: boolean | api.ChangedOnDisk = false;
  await attemptQueued(async () => {
    try {
      apply(
        await api.setFolderDescription(workspace, path, shown, description),
      );
      saved = true;
    } catch (refused) {
      if (!(refused instanceof api.ChangedOnDisk)) throw refused;
      saved = refused;
    }
  });
  return saved;
}

/**
 * Saves the settings of the folder at `path`, as a function of what it
 * sets as last saved; queued with the host saves.
 */
export function saveFolderSettings(
  workspace: WorkspaceRoot,
  path: string,
  change: (current: Settings) => Settings,
) {
  return queueSave(() =>
    attempt(async () => {
      const found = api.findFolder(treeOf(workspace, path), path);
      if (!found) throw new Error(`${path} is no longer in the workspace`);
      const shown = $state.snapshot(found.settings);
      apply(
        await api.saveFolderSettings(workspace, path, shown, change(shown)),
      );
    }),
  );
}

/** Saves the tags of the folder at `path`, as a function of its last tags. */
export function setFolderTags(
  workspace: WorkspaceRoot,
  path: string,
  change: (current: string[]) => string[],
) {
  return queueSave(() =>
    attempt(async () => {
      const found = api.findFolder(treeOf(workspace, path), path);
      if (!found) throw new Error(`${path} is no longer in the workspace`);
      const shown = $state.snapshot(found.tags);
      apply(await api.setFolderTags(workspace, path, shown, change(shown)));
    }),
  );
}

/**
 * The settings that apply to `item`, kept up to date as the workspace
 * changes; null until the core has answered. Call during component setup.
 * `of`: the workspace the item is in, when it is not the one shown.
 */
export function effectiveSettings(
  item: () => Item,
  of: WorkspaceRoot | null = null,
) {
  const state = $state({ current: null as EffectiveSettings | null });
  $effect(() => {
    const target = item();
    // Any edit can change what is inherited.
    const workspace = of ?? inventory.workspace?.root ?? NO_WORKSPACE;
    void inventory.workspace;
    let stale = false;
    api
      .resolveSettings(workspace, target)
      .then((settings) => {
        if (!stale) state.current = settings;
      })
      .catch((error) => {
        if (!stale) inventory.editError = String(error);
      });
    return () => {
      stale = true;
    };
  });
  return state;
}

/** Where a setting of `item` comes from, in words. */
export function describeOrigin(origin: Origin, item: Item): string {
  if (origin.kind === "default") return "default";
  if (origin.kind === "host") return "set on this host";
  if (item.kind === "folder" && item.path === origin.path) {
    return "set on this folder";
  }
  return origin.path === "" ? "from the workspace root" : `from ${origin.path}`;
}

/** Whether `origin` is `item` itself. */
export function isOwn(origin: Origin, item: Item): boolean {
  return item.kind === "host"
    ? origin.kind === "host"
    : origin.kind === "folder" && origin.path === item.path;
}
