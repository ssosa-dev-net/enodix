<script lang="ts">
  import { dateTimeText } from "./when";
  import IconButton from "./IconButton.svelte";
  // The Jobs side view (#69): the jobs running here at the top with their
  // progress, the workspace's saved jobs, its schedules on this computer
  // (#329), then every kept run, newest first. A run opens in a tab (its job's own tab if that is still open);
  // a running one can be cancelled from here.
  import Plus from "@lucide/svelte/icons/plus";
  import Square from "@lucide/svelte/icons/square";
  import FolderSelect from "./FolderSelect.svelte";
  import MenuButton from "./MenuButton.svelte";
  import { newJobEntries } from "./itemMenus";
  import ActivityDay from "./ActivityDay.svelte";
  import SavedJobsPanel from "./SavedJobsPanel.svelte";
  import SchedulesPanel from "./SchedulesPanel.svelte";
  import {
    cancelJob,
    listRuns,
    stepTitle,
    type RunList,
    type StoredRun,
  } from "./jobs";
  import { followKeptRuns, liveJob, liveJobs } from "./jobs.svelte";
  import { runTitles } from "./jobTabs.svelte";
  import { inventory, jobTargetLabel } from "./inventory.svelte";
  import { openRunTab } from "./views";

  const workspace = $derived(inventory.workspace);

  /** The folder a new job runs on ("" = the whole workspace). */
  let folder = $state("");
  const target = $derived({ kind: "folder" as const, path: folder });

  let list = $state<RunList | null>(null);
  /** Runs the shell says are still running (by id). */
  let running = $state<Set<string>>(new Set());
  let error = $state<string | null>(null);

  /** The readings asked for, and the one shown: an earlier one can answer
   * after a later one. */
  let asked = 0;
  let shown = 0;

  async function refresh() {
    const mine = ++asked;
    try {
      const runs = await listRuns();
      if (mine < shown) return;
      shown = mine;
      list = runs;
      running = new Set(runs.running);
      for (const entry of runs.runs)
        runTitles[entry.id] = stepTitle(entry.step);
      error = null;
    } catch (reason) {
      if (mine > shown) error = String(reason);
    }
  }

  // Refetched whenever a job starts or finishes, a run is deleted, and as
  // the workspace changes.
  $effect(() => {
    void liveJobs.revision;
    if (!inventory.workspace?.root) {
      list = null;
      return;
    }
    void refresh();
  });

  // A schedule's run comes while this is open, and ends (#602).
  $effect(() => followKeptRuns(() => list?.mark));

  function isRunning(id: string) {
    const job = liveJob(id);
    return job ? !job.finished : running.has(id);
  }

  /** "running", "ended" or "interrupted" (the app closed first). */
  function runState(entry: StoredRun) {
    if (isRunning(entry.id)) return "running";
    return entry.ended ? "ended" : "interrupted";
  }

  const runningRuns = $derived(
    list?.runs.filter((entry) => runState(entry) === "running") ?? [],
  );
  const pastRuns = $derived(
    list?.runs.filter((entry) => runState(entry) !== "running") ?? [],
  );

  /** How far a run got: live while its job runs here, else as kept. */
  function progress(entry: StoredRun): string {
    const job = liveJob(entry.id);
    const states = entry.hosts.map(
      (host) =>
        (job && !job.finished ? job.states[host.id] : undefined) ?? host.state,
    );
    const count = (kind: string) =>
      states.filter((state) => state.kind === kind).length;
    // A file already there needed nothing: it counts as done.
    const done = count("done") + count("alreadyThere");
    const failed = count("failed");
    const notTried = count("notTried");
    const cancelled = count("cancelled");
    const state = runState(entry);
    if (state === "running") {
      const ended = done + failed + notTried + cancelled;
      return `running, ${ended} of ${states.length} finished${failed ? `, ${failed} failed` : ""}`;
    }
    if (state === "interrupted") return "interrupted";
    // A scheduled run that could not run (#329).
    if (entry.not_run) return "not run";
    // Nothing went to the git store: the run's tab says why (#602).
    const git =
      entry.git_store?.kind === "failed" ? ", git store not updated" : "";
    return `${done} done${failed ? `, ${failed} failed` : ""}${notTried ? `, ${notTried} not tried` : ""}${cancelled ? `, ${cancelled} cancelled` : ""}${git}`;
  }

  /** What it ran on, and what started it: a saved job, a schedule. */
  function origin(entry: StoredRun): string {
    // The title of a job that is gone is its name already.
    const job =
      entry.saved_job && entry.step.kind !== "goneJob"
        ? ` · saved job ${entry.saved_job}`
        : "";
    const schedule = entry.schedule ? ` · schedule ${entry.schedule}` : "";
    return `${jobTargetLabel(entry.target)}${job}${schedule}`;
  }

  function when(stamp: string) {
    const date = new Date(stamp);
    return Number.isNaN(date.getTime()) ? stamp : dateTimeText(date);
  }

  function cancel(id: string) {
    const job = liveJob(id);
    if (!job) return;
    cancelJob(job.id).catch((reason) => (error = String(reason)));
  }
</script>

{#snippet row(entry: StoredRun)}
  {@const state = runState(entry)}
  <li>
    <button
      class="run"
      data-run={entry.id}
      data-run-state={state}
      data-run-not-run={entry.not_run ? "" : undefined}
      data-run-scheduled={entry.schedule}
      data-run-of-job={entry.saved_job}
      data-run-git-failed={entry.git_store?.kind === "failed" ? "" : undefined}
      title="Open this run in a tab: output, search, compare, save"
      onclick={() => openRunTab(entry.id)}
    >
      <span class="title">{stepTitle(entry.step)}</span>
      <span class="meta">{origin(entry)}</span>
      <span class="meta">{when(entry.started)} · {progress(entry)}</span>
    </button>
    {#if state === "running" && liveJob(entry.id)}
      <IconButton
        icon={Square}
        size="compact"
        variant="danger"
        data-run-cancel={entry.id}
        title="Cancel this job"
        label={`Cancel ${stepTitle(entry.step)}`}
        onclick={() => cancel(entry.id)}
      />
    {/if}
  </li>
{/snippet}

<div class="jobs" data-jobs-view>
  <header data-window-bar data-tauri-drag-region="deep"><h2>Jobs</h2></header>

  {#if !workspace}
    <p class="hint" data-needs-workspace>
      Jobs run on the hosts of a workspace: open or create one to see its saved
      jobs and runs here.
    </p>
    <ActivityDay />
  {:else}
    <div class="new">
      <FolderSelect
        tree={workspace.tree}
        name="new-job-folder"
        label="Folder the new job runs on"
        bind:value={folder}
      />
      <MenuButton
        label="New job"
        icon={Plus}
        variant="primary"
        marker="data-new-job"
        data-new-job-menu
        entries={newJobEntries(target, jobTargetLabel(target))}
      />
    </div>

    <div class="lists">
      {#if runningRuns.length > 0}
        <section class="group" data-runs-running={runningRuns.length}>
          <h3>Running</h3>
          <ul>
            {#each runningRuns as entry (entry.id)}
              {@render row(entry)}
            {/each}
          </ul>
        </section>
      {/if}

      <SavedJobsPanel />

      <SchedulesPanel runs={list?.runs ?? []} />

      <section class="group past" data-runs>
        <h3>Past runs</h3>
        {#if list === null}
          <p class="hint">Loading…</p>
        {:else if list.runs.length === 0 && list.damaged.length === 0}
          <p class="hint" data-runs-empty>
            No job has run in this workspace yet. Start one above, or from the
            menu of a host, a folder or a selection in Hosts. Its results stay
            here.
          </p>
        {:else}
          <ul aria-label="Runs, newest first">
            {#each pastRuns as entry (entry.id)}
              {@render row(entry)}
            {/each}
            {#each list.damaged as entry (entry.id)}
              <li class="damaged" data-run-damaged={entry.id}>
                <span class="title">{entry.id}</span>
                <span class="meta">Cannot be read: {entry.reason}</span>
              </li>
            {/each}
          </ul>
        {/if}
        {#if error}
          <p class="error" role="alert" data-runs-error>{error}</p>
        {/if}
      </section>
      <ActivityDay />
    </div>
  {/if}
</div>

<style>
  .jobs {
    height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    font-size: var(--text-sm);
  }

  header {
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--border);
  }

  h2 {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }

  .new {
    display: flex;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--border);
  }

  h3 {
    margin: 0;
    padding: var(--space-1-5) var(--space-3) var(--space-0-5);
    color: var(--text);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .group {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  /* The lists keep a height one can read in: a low window scrolls them
     together, rather than cutting each to a line or two. */
  .lists {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: auto;
  }

  .lists > :global(*) {
    flex: none;
  }

  .lists > .past {
    flex: 1 1 auto;
    min-height: 9rem;
    border-top: 1px solid var(--border);
  }

  .past ul {
    overflow: auto;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0 0 var(--space-1-5);
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
    padding: 0 var(--space-2) 0 var(--space-1-5);
  }

  .run {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    text-align: left;
    border-color: transparent;
    background: none;
    gap: 0;
    min-height: 0;
    padding: var(--space-0-5) var(--space-1-5);
  }

  .run:hover {
    background: var(--surface-raised);
  }

  .run span {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .run[data-run-state="running"] .title {
    color: var(--accent);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  li.damaged {
    flex-direction: column;
    align-items: flex-start;
    padding: var(--space-0-5) var(--space-3);
  }

  li.damaged .meta {
    color: var(--danger);
  }

  .hint {
    margin: var(--space-1-5) var(--space-3);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .error {
    margin: var(--space-1-5) var(--space-3);
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
</style>
