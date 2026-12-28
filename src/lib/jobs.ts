// Jobs: a saved snippet run on many hosts at once by the core, over its
// own headless sessions (see the core's `job` module), a config backup, or
// a Python script of the workspace run once for the hosts. The interface
// only shows the pre-flight list and the progress.

import { dateTimeText } from "./when";
import { Channel, invoke } from "@tauri-apps/api/core";
import { sizeTexts, sizeText } from "./files";
import type { JobRoute } from "./jumps.svelte";
import { guardedLines, type GuardHit, type GuardedLine } from "./paste";
import type { Environment, PlatformInUse } from "./workspace";
import { hostSavesDone } from "./hostSaves";
import { preferencesSaved } from "./preferences.svelte";
import type { WorkspaceRoot } from "./madeFor";

/** Which hosts a job runs on. */
export type JobTarget =
  | { kind: "folder"; path: string }
  /** The hosts a saved filter shows when the job is planned. */
  | { kind: "filter"; name: string }
  | { kind: "hosts"; ids: string[] };

/** What a job does on each host. */
export type JobStep =
  | {
      kind: "snippet";
      name: string;
      /** Values for the variables no host fills, the same for every host. */
      answers: Record<string, string>;
      /**
       * Carry on after errors: without it a host stops at the first output
       * line its platform's error patterns match (#156).
       */
      carryOn: boolean;
    }
  /** Fetches each configuration and keeps it in the config history. */
  | { kind: "configBackup" }
  /**
   * Runs the workspace's Python script at `path` once; its inventory holds
   * only the job's hosts.
   */
  | { kind: "script"; path: string }
  /**
   * Asks each host's device for its vendor, model, serial number and OS
   * version with NAPALM (the app's own script); kept with the run to
   * review and apply.
   */
  | { kind: "enrich" }
  /**
   * Asks each host for its neighbours over LLDP and CDP and keeps what it
   * tells for the neighbour list (`neighbours.ts`).
   */
  | { kind: "neighbours" }
  /**
   * Sends the local file `file` to each host into `destination` (a
   * folder; empty: each host's platform file folder; host variables
   * allowed), keeping its name. Without `overwrite`, a file of that name
   * and size is "already there" and another size fails.
   */
  | { kind: "sendFile"; file: string; destination: string; overwrite: boolean }
  /**
   * Fetches the file at `path` on each host (host variables allowed) into
   * `<folder>/<host>/`, keeping its name. A file already there is never
   * replaced: the new one gets a numbered name, unless `overwrite`.
   */
  | { kind: "fetchFile"; path: string; folder: string; overwrite: boolean }
  /**
   * What the saved job `name` did, which the workspace no longer has: only
   * in the kept run of a schedule that found it gone (#532). It cannot be
   * planned.
   */
  | { kind: "goneJob"; name: string };

/**
 * The host id a script job's one output (and state) goes under: no host
 * has it.
 */
export const SCRIPT_OUTPUT = "script";

/** What a config backup kept of one host's configuration. */
export type SaveOutcome =
  /** Changed (or the first): kept as a new version. */
  | { kind: "saved"; version: string; shrunk?: Shrunk }
  /** The same as the latest version, apart from ignored lines. */
  | { kind: "unchanged"; version: string };

/** How many lines the version before had and the new one has, when it is far
 * smaller (#512). */
export interface Shrunk {
  from: number;
  to: number;
}

/** What to say of a version that is far smaller than the one before. */
export function shrunkText({ from, to }: Shrunk): string {
  return `far smaller than the version before it: ${to} lines, was ${from}`;
}

/**
 * What a kept run is called: its snippet, its script, "Config backup", or
 * the saved job that is gone.
 */
export function stepTitle(step: JobStep): string {
  if (step.kind === "snippet") return step.name;
  if (step.kind === "script") return `Script ${step.path}`;
  if (step.kind === "enrich") return "Fill in from devices";
  if (step.kind === "neighbours") return "Find neighbours";
  if (step.kind === "sendFile") return `Send ${fileName(step.file)}`;
  if (step.kind === "fetchFile") return `Fetch ${fileName(step.path)}`;
  if (step.kind === "goneJob") return `Saved job ${step.name}`;
  return "Config backup";
}

/** The last part of a local path (either separator). */
export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/** The open workspace's Python scripts, by path relative to its folder. */
export function listScripts() {
  return invoke<string[]>("workspace_scripts");
}

/** A config backup's outcome, for the user. */
export function outcomeText(outcome: SaveOutcome): string {
  const when = versionTime(outcome.version);
  if (outcome.kind === "unchanged") return `Unchanged since version ${when}`;
  const saved = `Saved as version ${when}`;
  return outcome.shrunk ? `${saved}, ${shrunkText(outcome.shrunk)}` : saved;
}

/**
 * A version's name as a date and time in local time. Names end in `Z` when
 * they are UTC (`YYYY-MM-DD_HH-MM-SSZ[_n]`, since #163); older ones are
 * already local (`YYYY-MM-DD_HH-MM-SS[_n]`).
 */
export function versionTime(version: string): string {
  const match =
    /^(\d{4})-(\d{2})-(\d{2})_(\d{2})-(\d{2})-(\d{2})(Z)?(?:_(\d+))?$/.exec(
      version,
    );
  if (!match) return version;
  const [, y, mo, d, h, mi, s, utc, n] = match;
  const counter = n ? ` (${n})` : "";
  if (!utc) return `${y}-${mo}-${d} ${h}:${mi}:${s}${counter}`;
  const at = new Date(Date.UTC(+y, +mo - 1, +d, +h, +mi, +s));
  return `${dateTimeText(at)}${counter}`;
}

export interface PlannedHost {
  id: string;
  name: string;
  address: string;
  /**
   * How it is reached, as its settings say (#134): pre-flight marks a host
   * reached over telnet, whose login and commands go unencrypted.
   */
  protocol?: "ssh" | "telnet" | "raw" | "serial";
  /**
   * For a script or fill in job: reached over SSH with Legacy crypto on
   * (#496). The Python libraries lack the algorithms the switch is for.
   */
  legacyCrypto?: boolean;
  /** Telnet runs over TLS for it (#133): encrypted, not marked. */
  tls?: boolean;
  /**
   * For a host on a serial console: its port (#134). One job's host at a
   * time runs on a port, and a port open in a terminal fails the host.
   */
  serialPort?: string;
  /**
   * For a host on a serial console: the line the job logs out with at the
   * end (#134); none: the console stays logged in.
   */
  logout?: string;
  environment: Environment | null;
  /**
   * The platform definition that drives it (a script job: the platform as
   * written, "" if none).
   */
  platform: string;
  /** For sending a file: the path it gets on the host. */
  destination?: string;
  /** For fetching a file: the path it is fetched from on the host. */
  fetchFrom?: string;
  /** For fetching a file: the folder on this computer it goes into. */
  fetchInto?: string;
  /**
   * For a job that sends the definition's commands (a snippet, a config
   * backup) or a file into its file folder: the definition, and whether it
   * is the workspace's (#89).
   */
  platformInUse?: PlatformInUse;
  /**
   * Set when that definition comes from the workspace and is not approved
   * on this computer: the job cannot start with the host.
   */
  platformWarning?: string;
  /**
   * For sending a file: whether the upload is checked on the device
   * afterwards (#166), and with which command.
   */
  verification?: UploadVerification;
  /** For sending a file: how the free space is read before it is sent, where
   * SFTP does not say it (#686). */
  spaceReading?: SpaceReading;
  /** For a snippet job: what happens to the host when its device prints an error. */
  onError?: ErrorRule;
  /**
   * For a snippet or config backup job: the quiet time and the longest
   * command the host runs with, and where each comes from (#157).
   */
  timeouts?: HostTimeouts;
  /**
   * Set when a host key its run checks is not trusted yet (#129): the run
   * will refuse it unless the key is trusted first. Advice; the run decides.
   */
  hostKeys?: HostKeyWarning;
  /**
   * For a snippet or config backup job: what the host will be sent, in
   * order, with the secrets hidden (#158). Empty while variables are missing.
   */
  lines?: PlannedLine[];
  /** Whether those lines differ from what most hosts get. */
  differs?: boolean;
  /**
   * Which of `lines` run a command that can take a device down (#120),
   * numbered as those lines from 1; the start needs them confirmed where
   * the guard asks (`guardAsks`).
   */
  guarded?: GuardHit[];
}

/** Whether a job's start needs the user's yes to its guarded lines
 * (#120): a production host's always, another host's when the user's
 * preference says so. The shell holds a start to the same rule. */
export function guardAsks(plan: JobPlan, outsideProduction: boolean): boolean {
  return plan.hosts.some(
    (host) =>
      (host.guarded ?? []).length > 0 &&
      (host.environment === "production" || outsideProduction),
  );
}

/** Every host's guarded lines, each line once with the hosts it goes to. */
export function jobGuardedLines(plan: JobPlan): GuardedLine[] {
  return guardedLines(
    plan.hosts.map((host) => ({
      name: host.name,
      guarded: host.guarded ?? [],
    })),
  );
}

/** What a line of a host's pre-flight is for: "step" is a line of the
 * preview of a snippet with steps (#162), an answer, a stop or one step. */
export type LineKind =
  "privilege" | "enableSecret" | "paging" | "line" | "show" | "step";

/** One thing a host will be sent, as pre-flight shows it. */
export interface PlannedLine {
  kind: LineKind;
  /** The text, with secrets replaced by the hidden mark. */
  text: string;
}

/** What a line is for in a job of the kind `step`, in words (a snippet's own
 * lines have none, and what a search for neighbours asks says it itself). */
export function lineLabel(kind: LineKind, step: JobStep["kind"]): string {
  switch (kind) {
    case "privilege":
      return "enable";
    case "enableSecret":
      return "enable secret, if asked";
    case "paging":
      return "paging";
    case "show":
      return step === "neighbours" ? "" : "show config";
    default:
      return "";
  }
}

/** One host's lines as text, one per line (secrets hidden). */
export function hostLinesText(host: PlannedHost): string {
  return (host.lines ?? []).map((line) => line.text).join("\n");
}

/**
 * Every host's lines as text for "Copy all as text": each host under its
 * name, a blank line between hosts (secrets hidden).
 */
export function allLinesText(plan: JobPlan): string {
  return plan.hosts
    .filter((host) => (host.lines ?? []).length > 0)
    .map((host) => `# ${host.name}\n${hostLinesText(host)}`)
    .join("\n\n");
}

/** How a file job checks an upload on a host, as pre-flight shows it (#166). */
export type UploadVerification =
  | { kind: "command"; command: string; algorithm: string }
  | { kind: "off" }
  | { kind: "unavailable"; reason: string };

/** How a file job reads a host's free space where SFTP does not say (#686). */
export type SpaceReading =
  | { kind: "command"; command: string }
  | { kind: "unavailable"; reason: string };

/** What the check of the free space says of a host (#686). */
export type HostSpace =
  | { kind: "waiting" }
  | { kind: "checking" }
  | { kind: "enough"; free: number }
  | { kind: "short"; free: number; needed: number }
  /** The device does not say, or not in words the app reads. */
  | { kind: "unknown"; reason: string }
  | { kind: "alreadyThere" }
  | { kind: "failed"; reason: string }
  | { kind: "notTried"; reason: string }
  | { kind: "cancelled" };

/** What the check reports, `finished` last. */
export type SpaceEvent =
  | { kind: "host"; host: string; space: HostSpace }
  | { kind: "waitsFor"; host: string; what: string | null }
  | { kind: "finished" };

/** What a host said of its free space, for the user. */
export function spaceText(space: HostSpace): string {
  switch (space.kind) {
    case "waiting":
      return "Waiting";
    case "checking":
      return "Asking for its free space";
    case "enough":
      return `${sizeText(space.free)} free`;
    case "short": {
      const [free, needed] = sizeTexts(space.free, space.needed);
      return `the file does not fit: ${free} free, ${needed} needed`;
    }
    case "unknown":
      return `free space not known: ${space.reason}`;
    case "alreadyThere":
      return "The file is there already";
    case "failed":
      return `could not be asked: ${space.reason}`;
    case "notTried":
      return `not asked: ${space.reason}`;
    case "cancelled":
      return "not asked: the check was stopped";
  }
}

/**
 * Asks every host of the plan shown how much room it has, sending no file
 * (#686). Refused as its start would be. The check's number, to cancel it.
 */
export function checkSpace(
  plan: ShownPlan,
  ask: {
    confirmedProduction: string[];
    confirmedGuarded: boolean;
    parallel: number;
    goOnAnyway: boolean;
  },
  onEvent: (event: SpaceEvent) => void,
): Promise<number> {
  return invoke<number>("job_space_check", {
    plan: plan.id,
    previewed: plan.digest,
    ...ask,
    onEvent: new Channel<SpaceEvent>(onEvent),
  });
}

export function cancelSpaceCheck(check: number) {
  return invoke<void>("job_space_cancel", { check });
}

/** The rule a snippet job applies to a host's errors (#156). */
export type ErrorRule =
  | { kind: "stop"; patterns: string }
  | { kind: "carryOn" }
  | { kind: "noPatterns" };

/** Where a timeout comes from, by precedence: the job, its platform, the app. */
export type TimeoutSource = "job" | "platform" | "default";

/** The two times a host runs with (#157). */
export interface HostTimeouts {
  quiet: { seconds: number; source: TimeoutSource };
  longest: { seconds: number; source: TimeoutSource };
}

/**
 * What a job sets for itself, saved with it (#157): each optional, and
 * unset ones come from the platform, then the app.
 */
export interface JobSettings {
  /** Seconds a host may stay quiet without its prompt. */
  quietTimeout?: number;
  /** Seconds one command may take. */
  commandTimeout?: number;
  /** How many hosts run at once. */
  parallel?: number;
}

/** What the app uses for a quiet time, in seconds. */
export const DEFAULT_QUIET_SECONDS = 60;
/** What the app uses for the longest command, in seconds. */
export const DEFAULT_COMMAND_SECONDS = 30 * 60;
/** The most seconds either time may be: a day. */
export const MAX_TIMEOUT_SECONDS = 24 * 60 * 60;

/** A planned host's host keys that are not trusted yet. */
export interface HostKeyWarning {
  /** In the order the run meets them: the jump hosts, then the device. */
  keys: { jumpHost?: string; address: string; port: number }[];
  /** The warning, for the user. */
  message: string;
}

export interface SkippedHost {
  id: string;
  name: string;
  reason: { kind: string };
  /** Why, for the user. */
  message: string;
}

/** What is wrong with the settings file of a folder a job's hosts are in
 * (#514). */
export interface FolderProblem {
  /** The file, relative to the workspace folder. */
  file: string;
  /** What is wrong, for the user. */
  message: string;
  /** The names of the job's hosts below that folder, skipped ones too. */
  hosts: string[];
}

/** The most hosts named under one folder's problem. */
const NAMED_HOSTS = 10;

/** The hosts below a folder with a problem, by name. */
export function hostsBelowText(hosts: string[]): string {
  const more = hosts.length - NAMED_HOSTS;
  return more > 0
    ? `${hosts.slice(0, NAMED_HOSTS).join(", ")} and ${more} more`
    : hosts.join(", ");
}

/** The pre-flight list. */
export interface JobPlan {
  step: JobStep;
  hosts: PlannedHost[];
  skipped: SkippedHost[];
  /** The production hosts that will run: confirmed once. */
  production: string[];
  /** Variables to ask for once before the job can start. */
  missingVariables: string[];
  /** For sending a file: its name and size. */
  file?: { name: string; size: number };
  /** How many hosts run at once unless the run says otherwise. */
  defaultParallel: number;
  /** What the job sets for itself (#157). */
  settings: JobSettings;
  /**
   * The platform definitions from the workspace that drive a planned host
   * and are not approved on this computer (#89), each once: the job does
   * not start until they are approved or their hosts left out.
   */
  unapprovedPlatforms: PlatformInUse[];
  /** The ways through jump hosts its hosts take, those that run and those
   * left out for a login nobody would answer (#125). */
  routes?: JobRoute[];
  /** What is wrong with the settings files of its hosts' folders (#514). */
  folderProblems?: FolderProblem[];
  /** The saved job it is a run of (#602). */
  savedJob?: string;
}

export type HostState =
  | { kind: "waiting" }
  /** A host on a serial console waiting for its port (#134). */
  | { kind: "waitingForPort"; port: string }
  | { kind: "connecting" }
  | { kind: "running" }
  | { kind: "done" }
  /** A file job: the host already had a file of that name and size. */
  | { kind: "alreadyThere" }
  | { kind: "failed"; reason: string }
  /** Another host refused the same password, so it was not sent (#488). */
  | { kind: "notTried"; reason: string }
  | { kind: "cancelled" };

/** A host's state for the user, `labels` naming each kind. */
export function stateText(
  state: HostState,
  labels: Record<HostState["kind"], string>,
): string {
  return state.kind === "waitingForPort"
    ? `Waiting for ${state.port}`
    : labels[state.kind];
}

/** Whether a host has finished, one way or another. */
export function isFinal(state: HostState): boolean {
  return ["done", "alreadyThere", "failed", "notTried", "cancelled"].includes(
    state.kind,
  );
}

/** Why a host has nothing to show for the run, if the state says so. */
export function stateReason(state: HostState): string | null {
  return state.kind === "failed" || state.kind === "notTried"
    ? state.reason
    : null;
}

/** Each warning about the hosts' logins (#497) once, with the names of the
 * hosts it is about: many are often behind one jump host. */
export function groupedWarnings(
  hosts: { name: string; warnings: string[] | undefined }[],
): { warning: string; names: string[] }[] {
  const names = new Map<string, string[]>();
  for (const host of hosts) {
    for (const warning of host.warnings ?? []) {
      const known = names.get(warning);
      if (known) known.push(host.name);
      else names.set(warning, [host.name]);
    }
  }
  return [...names].map(([warning, names]) => ({ warning, names }));
}

/** What is said once hosts were not tried (#488), above "Go on anyway". */
export function notTriedText(hosts: number): string {
  const were = hosts === 1 ? "1 host was" : `${hosts} hosts were`;
  return `${were} not tried: a wrong password sent to every host can lock the account. If the devices have accounts of their own, go on anyway.`;
}

/** The file a file job sent: its hashes once the run ended. */
export interface SentFile {
  name: string;
  size: number;
  hashes?: { md5: string; sha256: string };
}

export interface HostResult {
  id: string;
  name: string;
  state: HostState;
  output: string;
  /** For a config backup that got the configuration. */
  backup: SaveOutcome | null;
  /** For a script: its exit status, if it exited with one. */
  exit_status: number | null;
  /** For a file job: the bytes sent, once the file went through. */
  bytes: number | null;
  /** For a fetch job: what was fetched. */
  fetched?: FetchedFile | null;
  /** What there is to know of its logins, though they worked (#497). */
  login_warnings?: string[];
}

/** The file a fetch job brought from a host. */
export interface FetchedFile {
  /** Where it was saved. */
  path: string;
  size: number;
  hashes?: { md5: string; sha256: string };
}

/** What a host told in a search for neighbours. */
export interface FoundNeighbours {
  count: number;
  /** What is to know besides: a protocol that is off, say. */
  notes: string[];
}

/** What was found, for the user. */
export function foundText({ count, notes }: FoundNeighbours): string {
  const found = count === 1 ? "1 neighbour" : `${count} neighbours`;
  return [found, ...notes].join("; ");
}

/** What writing a backup run to the git store did (#163). */
export type GitOutcome =
  | {
      kind: "committed";
      commit: string;
      hosts: number;
      files: string[];
      /** Lines the masking check found a value on that the rules had
       * left (#346): masked too, but worth a look. */
      mayHoldSecret?: { file: string; lines: number[] }[];
      refused?: RefusedFile[];
    }
  | { kind: "unchanged"; hosts: number; refused?: RefusedFile[] }
  | { kind: "failed"; reason: string };

/** A host's file the git store did not write, and why (#358): a link,
 * junction or hard link in its way, say. */
export interface RefusedFile {
  file: string;
  reason: string;
}

/** ` Not written: Site/r1.cfg (why).`, or nothing. */
function refusedText(refused: RefusedFile[] | undefined): string {
  if (!refused?.length) return "";
  const list = refused
    .map(({ file, reason }) => `${file} (${reason})`)
    .join("; ");
  return ` Not written: ${list}.`;
}

/** One line for the user about a git store outcome. */
export function gitOutcomeText(outcome: GitOutcome): string {
  if (outcome.kind === "failed")
    return `The git store was not updated: ${outcome.reason}`;
  const hosts = `${outcome.hosts} host${outcome.hosts === 1 ? "" : "s"}`;
  if (outcome.kind !== "committed")
    return `Nothing to commit to the git store: ${hosts} unchanged.${refusedText(outcome.refused)}`;
  const text = `Committed ${outcome.commit} to the git store: ${outcome.files.length} of ${hosts} changed.`;
  const refused = refusedText(outcome.refused);
  const flagged = outcome.mayHoldSecret ?? [];
  if (flagged.length === 0) return text + refused;
  const where = flagged
    .map(
      ({ file, lines }) =>
        `${file} line${lines.length === 1 ? "" : "s"} ${lines.join(", ")}`,
    )
    .join("; ");
  return `${text} May hold a secret (masked by the check, worth a look): ${where}.${refused}`;
}

export type JobEvent =
  | { kind: "state"; host: string; state: HostState }
  /** What a host's login waits for before it goes on ("r1 to accept the
   * same password", #622); null once that is over. */
  | { kind: "waitsFor"; host: string; what: string | null }
  | { kind: "output"; host: string; text: string }
  | {
      kind: "backup";
      host: string;
      outcome: SaveOutcome;
      /** Why it did not delete all the host's retention asks (#357). */
      retention?: string;
    }
  | { kind: "gitStore"; outcome: GitOutcome }
  /** A host told of its neighbours, and they are kept. */
  | { kind: "neighbours"; host: string; found: FoundNeighbours }
  | { kind: "progress"; host: string; done: number; total: number | null }
  | { kind: "finished"; hosts: HostResult[]; file?: SentFile };

/**
 * A plan as a pre-flight shows it: the shell keeps it under `id` until its
 * job starts or it is forgotten, and a Start names it (#121).
 */
export interface ShownPlan extends JobPlan {
  id: number;
  /**
   * What identifies exactly what the job will send; Start passes it back
   * and the core refuses a plan that sends anything else (#158).
   */
  digest: string;
}

/** Works out the pre-flight list (connects to nothing). `savedJob`: the one
 * it was opened from, whose run it stays while it does the same step. */
export async function planJob(
  workspace: WorkspaceRoot,
  target: JobTarget,
  step: JobStep,
  settings: JobSettings = {},
  savedJob?: string,
) {
  await hostSavesDone();
  return invoke<ShownPlan>("job_plan", {
    workspace,
    target,
    step,
    settings,
    savedJob,
  });
}

/** Lets the shell forget a plan no tab shows any more (closed, or planned
 * again). */
export function forgetPlan(plan: number) {
  return invoke<void>("job_plan_forget", { plan });
}

/** How many hosts a job runs at once unless the user says otherwise (a
 * file job: its plan's `defaultParallel`, 3). */
export const DEFAULT_PARALLEL = 10;
/** The same for a file job. */
export const DEFAULT_FILE_PARALLEL = 3;
/** The most hosts a job may run at once. */
export const MAX_PARALLEL = 50;

/** A started job: its id, and its kept run's. */
export interface StartedJob {
  id: number;
  run: string;
}

/**
 * Starts the kept plan `plan` (its pre-flight's), at most `parallel` hosts
 * at once (1 to `MAX_PARALLEL`), keeping its run on disk; `label` = what
 * it runs on. `confirmedProduction`: the production hosts the user
 * confirmed in that pre-flight (the shell refuses a plan whose production
 * hosts are not all there, and a plan it no longer keeps). `goOnAnyway`:
 * every host is logged in to, also once one refused the password (#488).
 * Its progress reaches every window as events (`jobs.svelte.ts`).
 */
export async function startJob(
  plan: number,
  confirmedProduction: string[],
  parallel: number,
  label: string,
  previewed: string,
  confirmedGuarded = false,
  goOnAnyway = false,
  ignoreSpace = false,
) {
  await preferencesSaved();
  return invoke<StartedJob>("job_start", {
    plan,
    previewed,
    confirmedProduction,
    confirmedGuarded,
    parallel,
    label,
    goOnAnyway,
    ignoreSpace,
  });
}

/** A host of a kept run. */
export interface RunHost {
  id: string;
  name: string;
  address: string;
  state: HostState;
  /** Its output file, relative to the run folder. */
  file: string;
  /** For a config backup: the version holding its configuration. */
  backup?: SaveOutcome;
  /** For a script: its exit status, once it exited with one. */
  exit_status?: number;
  /** For a file job: the path the file gets on the host. */
  destination?: string;
  /** For a file job: the bytes sent, once the file went through. */
  bytes?: number;
  /** For a fetch job: what was fetched, where, with its checksums. */
  fetched?: FetchedFile;
  /** For a search for neighbours: how many it told of. */
  neighbours?: FoundNeighbours;
  /** What there is to know of its logins, though they worked (#497). */
  login_warnings?: string[];
}

/** A kept run, as its description says. */
export interface StoredRun {
  id: string;
  workspace: string;
  target: JobTarget;
  step: JobStep;
  /** The saved job it was started from, by its name then (#602). */
  saved_job?: string;
  /** RFC 3339, local time. */
  started: string;
  /** null while it runs, or if the app closed first. */
  ended: string | null;
  hosts: RunHost[];
  skipped: { id: string; name: string; reason: string }[];
  /** For a script run: the hosts it ran for (`hosts` holds the script). */
  targets?: { id: string; name: string; address: string }[];
  /** For a file job: the file, with its hashes once the run ended. */
  file?: SentFile;
  /** Why it was cancelled when the user did not cancel it ("the app was
   * closed while the job ran"). */
  cancel_reason?: string;
  /** The schedule that started it (#329): `enodix-cli --scheduled`. */
  schedule?: string;
  /** Why a scheduled run did not run at all (#329): its logins are in the
   * vault, or its plan is not the one reviewed. It has no hosts. */
  not_run?: string;
  /** For a config backup with a git store: what was committed, or why
   * nothing could be (#532). */
  git_store?: GitOutcome;
}

export interface RunList {
  /** Newest first. */
  runs: StoredRun[];
  /** Run folders whose description cannot be read. */
  damaged: { id: string; reason: string }[];
  /** The runs whose jobs still run. */
  running: string[];
  /** Changes once another program keeps a run (`followKeptRuns`). */
  mark: string;
}

/** One host's output in a kept run. */
export interface OutputRef {
  run: string;
  host: string;
}

export interface SearchHit {
  host: string;
  name: string;
  count: number;
  lines: { number: number; text: string }[];
}

export type DiffLine =
  | { kind: "same"; old: number; new: number; text: string }
  | { kind: "removed"; old: number; text: string }
  | { kind: "added"; new: number; text: string };

/** The open workspace's kept runs, newest first. */
export function listRuns() {
  return invoke<RunList>("job_runs");
}

export function runOutput(workspace: WorkspaceRoot, output: OutputRef) {
  return invoke<string>("job_run_output", { workspace, output });
}

/** The hosts of a run whose output holds `text`, ignoring case. */
export function searchRun(workspace: WorkspaceRoot, run: string, text: string) {
  return invoke<SearchHit[]>("job_run_search", { workspace, run, text });
}

/** A line diff of two hosts' output, `old` first. */
export function compareOutputs(
  workspace: WorkspaceRoot,
  old: OutputRef,
  new_: OutputRef,
) {
  return invoke<DiffLine[]>("job_compare", { workspace, old, new: new_ });
}

/** A cell of a table: a text, or all that a value of the template found. */
export type TableCell = string | (string | Record<string, string | null>)[];

/** A host with no row in a table, and why. */
export interface WithoutTable {
  host: string;
  name: string;
  reason: string;
}

/** What the hosts of a run answered to a command (#712). */
export interface CommandTable {
  /** The command in full, however it was typed. */
  name: string;
  columns: string[];
  rows: { host: string; name: string; cells: TableCell[] }[];
  /** The rows past those given: a CSV file has them all. */
  more: number;
  emptyColumns: string[];
  without: WithoutTable[];
}

/** A command that has no table, with the names of the hosts it was sent to. */
export interface UntabledCommand {
  typed: string;
  /** It is short for several commands, so none was guessed. */
  unclear: boolean;
  hosts: string[];
}

export interface RunTables {
  commands: { name: string; hosts: number }[];
  /** What was typed that has no table. */
  untabled: UntabledCommand[];
  table: CommandTable | null;
  /** Hosts nothing can be read from, whatever the command. */
  unread: WithoutTable[];
  /** What is wrong with the workspace's own templates. */
  problems: string[];
}

/** The answers to `command` (the run's first when null) as a table. */
export function runTable(
  workspace: WorkspaceRoot,
  run: string,
  command: string | null,
) {
  return invoke<RunTables>("job_run_table", { workspace, run, command });
}

/** Writes all of the table to the file at `path`, as CSV. */
export function exportRunTable(
  workspace: WorkspaceRoot,
  run: string,
  command: string,
  path: string,
) {
  return invoke<void>("job_run_table_export", {
    workspace,
    run,
    command,
    path,
  });
}

/** Copies a run into `folder`; the copy's path. */
export function exportRun(
  workspace: WorkspaceRoot,
  run: string,
  folder: string,
) {
  return invoke<string>("job_run_export", { workspace, run, folder });
}

/** Deletes a run from disk (refused while it runs). */
export function deleteRun(workspace: WorkspaceRoot, run: string) {
  return invoke<void>("job_run_delete", { workspace, run });
}

/** How many runs, of every workspace, keeping them for `days` days would
 * delete now (#510). */
export function countOldRuns(days: number) {
  return invoke<number>("job_runs_older_than", { days });
}

/**
 * Plans a kept run again on its target, as the workspace is now;
 * `notTried`: only on the hosts it did not try (#488).
 */
export async function planAgain(
  workspace: WorkspaceRoot,
  run: string,
  notTried = false,
) {
  await hostSavesDone();
  return invoke<{ target: JobTarget; plan: ShownPlan }>("job_run_again", {
    workspace,
    run,
    notTried,
  });
}

/** A kept version of a host's configuration. */
export interface ConfigVersion {
  /** Its name: the UTC time it was saved, `YYYY-MM-DD_HH-MM-SSZ[_n]`
   * (older ones: local time, no `Z`). */
  id: string;
  lines: number;
  bytes: number;
}

/** What a host's last config backup did. */
export type LastBackup = "first" | "changed" | "unchanged";

/** A host with kept configurations (the Backups view, #70). */
export interface BackedUpHost {
  host: string;
  /** How many versions are kept. */
  versions: number;
  /** The newest version's name. */
  newest: string;
  /** When it was last backed up, `YYYY-MM-DD_HH-MM-SS` (local time): the
   * newest version's time, or a later backup's that changed nothing. */
  lastBackup: string;
  last: LastBackup;
}

/** The open workspace's hosts with kept configurations, in tree order. */
export function backedUpHosts() {
  return invoke<BackedUpHost[]>("config_backed_up");
}

/** The kept versions of a host's configuration, newest first. */
export function configVersions(workspace: WorkspaceRoot, host: string) {
  return invoke<ConfigVersion[]>("config_versions", { workspace, host });
}

export function configVersion(
  workspace: WorkspaceRoot,
  host: string,
  version: string,
) {
  return invoke<string>("config_version", { workspace, host, version });
}

/** A line diff of two versions of a host's configuration, `old` first. */
export function diffConfigs(
  workspace: WorkspaceRoot,
  host: string,
  old: string,
  new_: string,
) {
  return invoke<DiffLine[]>("config_diff", { workspace, host, old, new: new_ });
}

/** A search over every host's latest configuration (#163). */
export interface ConfigSearchQuery {
  query: string;
  /** `query` is a regular expression, else literal text. */
  regex: boolean;
  /** Letter case counts; off by default. */
  caseSensitive: boolean;
}

/** A line of a host's latest configuration that matched. */
export interface ConfigMatch {
  host: string;
  version: string;
  /** The line's number, from 1. */
  line: number;
  text: string;
  before: string[];
  after: string[];
}

export interface ConfigSearchResults {
  matches: ConfigMatch[];
  /** More lines matched than the search returned. */
  capped: boolean;
  /** How many hosts with a backed-up configuration were searched. */
  hostsSearched: number;
  /** Hosts whose latest version could not be read, with why. */
  unreadable: string[];
}

/** Searches the newest version of every host's configuration. */
export function searchConfigs(
  workspace: WorkspaceRoot,
  search: ConfigSearchQuery,
) {
  return invoke<ConfigSearchResults>("config_search", {
    workspace,
    search: { ...search, context: 2 },
  });
}

/** The newest versions of two hosts and the diff between them. */
export interface HostComparison {
  oldVersion: string;
  newVersion: string;
  lines: DiffLine[];
}

/** A line diff of the newest configurations of two hosts, `first` old. */
export function compareHostConfigs(
  workspace: WorkspaceRoot,
  first: string,
  second: string,
) {
  return invoke<HostComparison>("config_compare_hosts", {
    workspace,
    first,
    second,
  });
}

/**
 * The text of a version as it leaves the app for the clipboard: with its
 * secrets masked when the preference "mask secrets in copies" is on.
 */
export async function configTextForExport(
  workspace: WorkspaceRoot,
  host: string,
  version: string,
) {
  await preferencesSaved();
  return invoke<string>("config_text_for_export", { workspace, host, version });
}

/** Copies a version into `folder`; the copy's path (masked per the preference). */
export async function exportConfig(
  workspace: WorkspaceRoot,
  host: string,
  version: string,
  folder: string,
) {
  await preferencesSaved();
  return invoke<string>("config_export", { workspace, host, version, folder });
}

/**
 * A job saved under a name in the workspace (`_jobs.yaml`): a snippet (with
 * the answers it keeps) or a script, on a folder, a saved filter or one
 * host.
 */
export interface SavedJob {
  name: string;
  step: JobStep;
  target: JobTarget;
  /**
   * Variables whose answers the jobs file holds but are never used, their
   * names looking like secrets (#126): asked at each run. Names only.
   */
  ignored_answers?: string[];
  /** What the job sets for itself: its times and hosts at once (#157). */
  settings?: JobSettings;
}

/** A saved job as the workspace lists it. */
export interface ListedSavedJob extends SavedJob {
  /** What is gone (its snippet, script, folder, filter or host), so it cannot run. */
  problem: string | null;
}

/**
 * Why `step` on `target` cannot be saved as a job, or null if it can: a
 * config backup, or a list of several hosts.
 */
export function unsaveable(step: JobStep, target: JobTarget): string | null {
  if (step.kind === "configBackup") {
    return "A config backup cannot be saved as a job.";
  }
  if (step.kind === "enrich") {
    return "Filling in from devices cannot be saved as a job.";
  }
  if (step.kind === "neighbours") {
    return "A search for neighbours cannot be saved as a job.";
  }
  if (step.kind === "goneJob") {
    return "The saved job is gone: there is nothing to save again.";
  }
  if (target.kind === "hosts" && target.ids.length !== 1) {
    return "Only a job on a folder, a saved filter or one host can be saved.";
  }
  return null;
}

/** What a saved job reads or writes on this computer, as the workspace says,
 * before the user has said it may (#686). */
export interface FileJobQuestion {
  job: string;
  action: "send" | "fetch";
  /** The file it reads here, or the folder it writes into. */
  local: string;
  /** The folder on the devices ("": each platform's), or the file there. */
  remote: string;
  overwrite: boolean;
  target: JobTarget;
  /** What the yes is to: given back with it. */
  digest: string;
}

/** What to ask before the saved job `name` runs here; null: nothing. */
export async function savedJobQuestion(workspace: WorkspaceRoot, name: string) {
  await hostSavesDone();
  return invoke<FileJobQuestion | null>("saved_job_question", {
    workspace,
    name,
  });
}

/** Approves the saved job of `question` on this computer, as shown. */
export function approveSavedJob(
  workspace: WorkspaceRoot,
  question: FileJobQuestion,
) {
  return invoke("saved_job_approve", {
    workspace,
    name: question.job,
    digest: question.digest,
  });
}

/** Plans the saved job `name` as the workspace is now; kept for `startJob`. */
export async function planSavedJob(workspace: WorkspaceRoot, name: string) {
  await hostSavesDone();
  return invoke<{ target: JobTarget; plan: ShownPlan }>("saved_job_plan", {
    workspace,
    name,
  });
}

/** Cancels a running job, keeping the output collected. */
export function cancelJob(id: number) {
  return invoke<void>("job_cancel", { id });
}
