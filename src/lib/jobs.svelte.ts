// The jobs started in this app run, with their progress, kept apart from
// the tabs that show them: closing a job's tab leaves it running (the shell
// drives it and keeps its run on disk), and the rail's Jobs icon counts the
// running ones.
//
// The shell keeps the record (#77, the core's `job::LiveJobs`) for every
// window: it announces each job as it starts (`job-started`) and
// broadcasts its events numbered (`job-event`). A window reads the record
// when it starts (`startLiveJobs`), so a reloaded page or a detached
// window opened late shows what already happened, then applies only the
// events numbered after what it read. A job that the app started by itself
// is forgotten as it ends (`job-forgotten`): no tab closes on it.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { inventory } from "./inventory.svelte";
import {
  startJob,
  type HostState,
  type JobEvent,
  type JobPlan,
  type JobTarget,
  type GitOutcome,
  type SaveOutcome,
  type FetchedFile,
  type FoundNeighbours,
  type SentFile,
  type ShownPlan,
} from "./jobs";
import { NO_WORKSPACE, type WorkspaceRoot } from "./madeFor";

/** A job started in this app run, and what it has reported so far. */
export interface LiveJob {
  id: number;
  /** The root of the workspace it runs in (run ids are per workspace). */
  workspace: WorkspaceRoot;
  /** Its kept run. */
  run: string;
  /** What it runs on, for the user. */
  label: string;
  target: JobTarget;
  plan: JobPlan;
  states: Record<string, HostState>;
  /** What each host's login waits for now, if it does (#622); live only. */
  waits: Record<string, string>;
  outputs: Record<string, string>;
  /** What a config backup kept, per host. */
  backups: Record<string, SaveOutcome>;
  /** Why a backup did not delete all its host's retention asks (#357),
   * per host; live only. */
  retention?: Record<string, string>;
  /** What writing a backup run to the git store did, when one is named. */
  gitStore: GitOutcome | null;
  /** A script's exit status, once it ended with one. */
  exits: Record<string, number>;
  /** A file job's latest progress per host: `[done, total]`. */
  progress: Record<string, [number, number | null]>;
  /** A file job's bytes sent per host, once its file went through. */
  bytes: Record<string, number>;
  /** A fetch job's file per host, once it was fetched. */
  fetched: Record<string, FetchedFile>;
  /** What each host told of in a search for neighbours. */
  neighbours: Record<string, FoundNeighbours>;
  /** What there is to know of the hosts' logins, though they worked (#497),
   * once the job ended. */
  loginWarnings: Record<string, string[]>;
  /** A file job's file, once it ended (with its hashes). */
  file: SentFile | null;
  finished: boolean;
  /** The number of the latest event it holds. */
  events: number;
}

/** A job's event as the shell broadcasts it. */
interface JobBroadcast {
  id: number;
  /** Counts from 1 per job. */
  number: number;
  event: JobEvent;
}

export const liveJobs = $state({
  jobs: [] as LiveJob[],
  /** +1 whenever a job starts or finishes, runs are deleted, or another
   * program kept one while a list is open (the run lists refetch). */
  revision: 0,
  /** +1 whenever a backup keeps or checks a configuration (a job's, or a
   * backup on login): the config views refetch. */
  configs: 0,
  /** +1 whenever a search for neighbours keeps something: the neighbour
   * list refetches. */
  neighbours: 0,
});

/** Notes that a backup kept or checked a configuration. */
export function noteBackup() {
  liveJobs.configs += 1;
}

/** The open workspace's root, or `NO_WORKSPACE` with none. */
function openRoot(): WorkspaceRoot {
  return inventory.workspace?.root ?? NO_WORKSPACE;
}

/**
 * How many jobs are still running: in the open workspace, or
 * (`elsewhere`) in the others.
 */
export function runningCount(elsewhere = false): number {
  return liveJobs.jobs.filter(
    (job) => !job.finished && (job.workspace === openRoot()) !== elsewhere,
  ).length;
}

/** The live job that keeps the open workspace's run `run`. */
export function liveJob(run: string): LiveJob | undefined {
  return liveJobs.jobs.find(
    (job) => job.run === run && job.workspace === openRoot(),
  );
}

/** The most characters of a host's output shown while its job runs. */
const RUNNING_OUTPUT = 512 * 1024;

/**
 * The last part of a host's long output, from the start of a line. The whole
 * output is there once the job is finished.
 */
function tail(output: string): string {
  // Cut only now and then, not at every line.
  if (output.length <= 2 * RUNNING_OUTPUT) return output;
  const from = output.indexOf("\n", output.length - RUNNING_OUTPUT) + 1;
  const last = output.slice(from || output.length - RUNNING_OUTPUT);
  return `(The start is left out until the job is finished.)\n${last}`;
}

/** Takes a running job's `event` into `job` (exported for its tests). */
export function apply(job: LiveJob, event: JobEvent) {
  if (event.kind === "state") {
    job.states[event.host] = event.state;
    delete job.waits[event.host];
  } else if (event.kind === "waitsFor") {
    if (event.what === null) delete job.waits[event.host];
    else job.waits[event.host] = event.what;
  } else if (event.kind === "output") {
    job.outputs[event.host] = tail(
      (job.outputs[event.host] ?? "") + event.text,
    );
  } else if (event.kind === "backup") {
    job.backups[event.host] = event.outcome;
    if (event.retention) {
      job.retention = { ...job.retention, [event.host]: event.retention };
    }
    noteBackup();
  } else if (event.kind === "gitStore") {
    job.gitStore = event.outcome;
  } else if (event.kind === "neighbours") {
    job.neighbours[event.host] = event.found;
    liveJobs.neighbours += 1;
  } else if (event.kind === "progress") {
    job.progress[event.host] = [event.done, event.total];
  } else {
    for (const host of event.hosts) {
      job.states[host.id] = host.state;
      job.outputs[host.id] = host.output;
      if (host.backup) job.backups[host.id] = host.backup;
      if (host.exit_status !== null) job.exits[host.id] = host.exit_status;
      if (host.bytes !== null) job.bytes[host.id] = host.bytes;
      if (host.fetched) job.fetched[host.id] = host.fetched;
      if (host.login_warnings) job.loginWarnings[host.id] = host.login_warnings;
    }
    job.waits = {};
    job.file = event.file ?? null;
    job.finished = true;
    liveJobs.revision += 1;
    // The hosts that told nothing of their neighbours are kept as such now.
    liveJobs.neighbours += 1;
    noteBackup();
  }
}

/** The jobs that the shell forgot by itself: a record read before that may
 * be answered after it. */
const forgotten = new Set<number>();

/** Takes in a job's record, unless the one held is as new. */
function adopt(record: LiveJob) {
  if (forgotten.has(record.id)) return;
  const index = liveJobs.jobs.findIndex((job) => job.id === record.id);
  if (index < 0) {
    liveJobs.jobs.push(record);
    liveJobs.revision += 1;
  } else if (liveJobs.jobs[index].events < record.events) {
    // In place: tabs hold the entry.
    Object.assign(liveJobs.jobs[index], record);
    liveJobs.revision += 1;
  }
}

/** Applies a broadcast event once, in order. */
function receive({ id, number, event }: JobBroadcast) {
  const job = liveJobs.jobs.find((entry) => entry.id === id);
  // Already in the record read (or one missed: the record is read again).
  if (!job || number <= job.events) return;
  if (number !== job.events + 1) {
    void reload();
    return;
  }
  job.events = number;
  apply(job, event);
}

/** Lets go of a job that the shell forgot. Its run is on disk. */
function forget(id: number) {
  forgotten.add(id);
  liveJobs.jobs = liveJobs.jobs.filter((job) => job.id !== id);
  liveJobs.revision += 1;
}

async function reload() {
  const records = await invoke<LiveJob[]>("jobs_live");
  for (const record of records) adopt(record);
}

/** How often an open list of runs asks whether another program (a schedule's
 * `enodix-cli`) keeps new ones: nothing announces those. */
export const RUNS_LOOK_MS = 5000;

/** What the open lists of runs were last read with (their `mark`). */
const runLists = new Set<() => string | undefined>();
let runsTimer: ReturnType<typeof setInterval> | undefined;
let lookingAtRuns = false;

/** Has the lists read again if one is out of date. */
async function lookAtRuns() {
  if (lookingAtRuns) return;
  lookingAtRuns = true;
  try {
    const now = await invoke<string>("job_runs_mark");
    const old = [...runLists].some((listed) => (listed() ?? now) !== now);
    if (old) liveJobs.revision += 1;
  } catch {
    // No workspace is open, or its runs can't be read: the list says so.
  } finally {
    lookingAtRuns = false;
  }
}

/**
 * Keeps a list of runs up to date while it is open (#602): once the kept
 * runs are not as of `listed` (the mark they were read with, undefined
 * before that), `liveJobs.revision` moves on. Returns what ends it.
 */
export function followKeptRuns(listed: () => string | undefined): () => void {
  if (runLists.size === 0) {
    runsTimer = setInterval(() => void lookAtRuns(), RUNS_LOOK_MS);
  }
  runLists.add(listed);
  return () => {
    runLists.delete(listed);
    if (runLists.size === 0) clearInterval(runsTimer);
  };
}

let started: Promise<void> | null = null;

/**
 * Follows the shell's record of live jobs: listens first, then reads it,
 * so nothing falls between. Events of jobs not yet read wait for it. Once
 * per window; the window lives as long as the listeners.
 */
export function startLiveJobs(): Promise<void> {
  started ??= (async () => {
    let loaded = false;
    const early: JobBroadcast[] = [];
    await listen<LiveJob>("job-started", (event) => adopt(event.payload));
    await listen<number>("job-forgotten", (event) => forget(event.payload));
    // A backup on login, from any window's terminal (#78; not awaited:
    // the live jobs are read meanwhile).
    void listen("config-saved", () => noteBackup());
    // Runs deleted by age (#510).
    void listen("runs-deleted", () => (liveJobs.revision += 1));
    await listen<JobBroadcast>("job-event", (event) => {
      if (loaded) receive(event.payload);
      else early.push(event.payload);
    });
    await reload();
    loaded = true;
    for (const broadcast of early) receive(broadcast);
  })();
  return started;
}

/**
 * Starts the kept plan `plan` (on `target`), at most `parallel` hosts at
 * once; `confirmedProduction` = the production hosts its pre-flight's user
 * confirmed. Its progress is kept here, as in every window. Errors (a plan
 * no longer kept, production not confirmed) propagate.
 */
export async function launchJob(
  plan: ShownPlan,
  confirmedProduction: string[],
  target: JobTarget,
  label: string,
  parallel: number,
  confirmedGuarded = false,
  goOnAnyway = false,
  ignoreSpace = false,
): Promise<LiveJob> {
  void startLiveJobs();
  const begun = await startJob(
    plan.id,
    confirmedProduction,
    parallel,
    label,
    plan.digest,
    confirmedGuarded,
    goOnAnyway,
    ignoreSpace,
  );
  // Its announcement can come after the answer.
  let job = liveJobs.jobs.find((entry) => entry.id === begun.id);
  if (!job) {
    adopt({
      id: begun.id,
      workspace: openRoot(),
      run: begun.run,
      label,
      target,
      plan,
      states: {},
      waits: {},
      outputs: {},
      backups: {},
      gitStore: null,
      exits: {},
      progress: {},
      bytes: {},
      fetched: {},
      neighbours: {},
      loginWarnings: {},
      file: null,
      finished: false,
      events: 0,
    });
    job = liveJobs.jobs.find((entry) => entry.id === begun.id)!;
  }
  return job;
}

/** Forgets finished jobs other than `keep`, here and in the shell's
 * record (their runs stay on disk). */
export function forgetFinished(keep: string | null = null) {
  liveJobs.jobs = liveJobs.jobs.filter(
    (job) => !job.finished || job.run === keep,
  );
  void invoke("jobs_forget_finished", { keep });
}
