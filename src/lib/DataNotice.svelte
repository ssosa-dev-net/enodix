<script lang="ts">
  // What the start found about where the app's data is (#128): a move to
  // the local data folder that failed or waits, or data in both folders. A
  // card in the corner that never takes focus, shown until dismissed.
  import { onMount } from "svelte";
  import {
    dataNotices,
    runsCleaned,
    type CleanedRuns,
    type DataNotice,
  } from "./workspace";

  let notices = $state<DataNotice[]>([]);
  let cleaned = $state<CleanedRuns | null>(null);

  const plural = (count: number, what: string) =>
    `${count} ${what}${count === 1 ? "" : "s"}`;

  onMount(() => {
    dataNotices().then(
      (found) => (notices = found),
      () => {},
    );
    // Kept runs cleaned of secret answers at this start (#94).
    runsCleaned().then(
      (found) => (cleaned = found),
      () => {},
    );
  });
</script>

{#if notices.length > 0 || cleaned}
  <aside
    class="notice"
    aria-live="polite"
    data-data-notice={notices.length + (cleaned ? 1 : 0)}
  >
    <p class="title">
      {notices.length > 0 ? "Where your data is" : "Kept job runs"}
    </p>
    {#each notices as notice, index (index)}
      <p
        class="detail"
        data-data-notice-item={notice.kind}
        data-data-notice-what={notice.what}
      >
        {notice.message}
      </p>
    {/each}
    {#if cleaned}
      <p
        class="detail"
        data-data-notice-item="runsCleaned"
        data-runs-cleaned={cleaned.runs}
      >
        {#if cleaned.runs > 0}
          {plural(cleaned.answers, "answer")} to secret-looking variables (passwords,
          keys, communities...) removed from {plural(
            cleaned.runs,
            "kept job run",
          )}. Kept runs no longer hold them; Run again asks for them.
        {/if}
        {#if cleaned.left.length > 0}
          {plural(cleaned.left.length, "failure reason")} may still quote an answer
          too short to tell from ordinary text, and {cleaned.left.length === 1
            ? "was"
            : "were"} left as {cleaned.left.length === 1
            ? "it was"
            : "they were"}.
        {/if}
        {#if cleaned.failed.length > 0}
          {plural(cleaned.failed.length, "kept run")} could not be cleaned and will
          be tried again at the next start: {cleaned.failed.join("; ")}
        {/if}
      </p>
    {/if}
    <div class="actions">
      <button
        type="button"
        data-data-notice-dismiss
        onmousedown={(event) => event.preventDefault()}
        onclick={() => {
          notices = [];
          cleaned = null;
        }}>Dismiss</button
      >
    </div>
  </aside>
{/if}

<style>
  .notice {
    position: fixed;
    right: 1rem;
    top: 3rem; /* below the top bar */
    z-index: 12;
    width: min(26rem, calc(100% - 2rem));
    max-height: calc(100% - 6rem);
    overflow: auto;
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-3) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .detail {
    color: var(--muted);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
