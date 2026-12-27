<script lang="ts">
  // Today in the Jobs side view (#153): what was sent to devices from this
  // computer today, newest first: job runs, snippet steps and confirmed
  // pastes, each with who did it, and the session logs that could not be
  // closed (#363). The core keeps and orders the list; this
  // only shows it. It is fetched when the view opens, when a job starts or
  // finishes, by Refresh (steps and pastes announce nothing), on focus or
  // visibility, and when the date changes.
  import { timeOfDay } from "./when";
  import RefreshCw from "@lucide/svelte/icons/refresh-cw";
  import IconButton from "./IconButton.svelte";
  import {
    activityDay,
    KIND_NAMES,
    operatorLabel,
    type ActivityEntry,
  } from "./activity";
  import { liveJobs } from "./jobs.svelte";

  let entries = $state<ActivityEntry[] | null>(null);
  let error = $state<string | null>(null);
  // How many answers were shown (the smoke test's proof that Refresh asked).
  let answers = $state(0);

  // Each request is numbered: an answer that is not of the latest is dropped.
  let latest = 0;
  async function refresh() {
    const mine = ++latest;
    try {
      const got = await activityDay();
      if (mine !== latest) return;
      entries = got;
      error = null;
      answers += 1;
    } catch (reason) {
      if (mine !== latest) return;
      error = String(reason);
    }
  }

  $effect(() => {
    void liveJobs.revision;
    void refresh();
  });

  // The list is of today: it is fetched again when the window comes back
  // into view or focus, and when the date rolls over while it stays open
  // (checked every minute).
  const dayOf = () => new Date().toDateString();
  let loadedOn = dayOf();
  $effect(() => {
    const again = () => {
      loadedOn = dayOf();
      void refresh();
    };
    const visible = () => {
      if (document.visibilityState === "visible") again();
    };
    const tick = setInterval(() => {
      if (dayOf() !== loadedOn) again();
    }, 60_000);
    window.addEventListener("focus", again);
    document.addEventListener("visibilitychange", visible);
    return () => {
      clearInterval(tick);
      window.removeEventListener("focus", again);
      document.removeEventListener("visibilitychange", visible);
    };
  });

  function time(stamp: string) {
    const date = new Date(stamp);
    return Number.isNaN(date.getTime()) ? stamp : timeOfDay(date);
  }
</script>

<section class="group" data-activity data-activity-answers={answers}>
  <h3>
    Today
    <IconButton
      icon={RefreshCw}
      size="compact"
      data-activity-refresh
      title="Look again: steps and pastes are not announced"
      label="Refresh today's activity"
      onclick={() => void refresh()}
    />
  </h3>
  {#if entries === null && !error}
    <p class="hint">Loading…</p>
  {:else if entries && entries.length === 0}
    <p class="hint" data-activity-empty>
      Nothing was sent to a device from this computer today. Job runs, snippet
      steps and confirmed pastes are listed here with who did them, and so are
      session logs that could not be closed.
    </p>
  {:else if entries}
    <ul aria-label="Today's activity, newest first">
      {#each entries as entry, index (index)}
        <li
          data-activity-entry
          data-activity-kind={entry.kind}
          data-activity-run={entry.run}
        >
          <span class="title">{entry.what}</span>
          <span class="meta" data-activity-who
            >{KIND_NAMES[entry.kind]} · {time(entry.at)} · {operatorLabel(
              entry.operator,
            )}</span
          >
          {#if entry.hosts.length > 0}
            <span class="meta" data-activity-hosts
              >{entry.hosts.join(", ")}</span
            >
          {/if}
          {#if entry.outcome}
            <span class="meta" data-activity-outcome>{entry.outcome}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}
    <p class="error" role="alert" data-activity-error>{error}</p>
  {/if}
</section>

<style>
  .group {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  h3 {
    margin: 0;
    padding: var(--space-1-5) var(--space-3) var(--space-0-5);
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0 0 var(--space-1-5);
    max-height: 14rem;
    overflow: auto;
  }

  li {
    display: flex;
    flex-direction: column;
    padding: var(--space-0-5) var(--space-3);
  }

  li span {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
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
