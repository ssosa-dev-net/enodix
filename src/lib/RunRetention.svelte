<script lang="ts">
  // The Preferences view's job runs section (#510): how many days this
  // computer keeps them. What a new number would delete at once is counted
  // and asked first: "3" on the way to "30" must not cost a month of runs.
  import { countOldRuns } from "./jobs";
  import {
    changePreferences,
    MAX_RUN_KEEP_DAYS,
    preferences,
  } from "./preferences.svelte";

  const current = $derived(preferences.current.runKeepDays);

  let field: HTMLInputElement;
  /** The days typed that would delete runs now, until the user's answer. */
  let asked = $state<{ days: number; runs: number } | null>(null);
  let failed = $state<string | null>(null);

  let latest = 0;

  async function choose(typed: string) {
    const mine = ++latest;
    asked = null;
    failed = null;
    const wanted = typed.trim() === "" ? 0 : Number(typed);
    if (!Number.isInteger(wanted) || wanted < 0) {
      field.value = String(current);
      return;
    }
    const days = Math.min(wanted, MAX_RUN_KEEP_DAYS);
    field.value = String(days);
    if (days === current) return;
    try {
      const runs = days === 0 ? 0 : await countOldRuns(days);
      if (mine !== latest) return;
      if (runs > 0) asked = { days, runs };
      else await changePreferences({ runKeepDays: days });
    } catch (error) {
      if (mine !== latest) return;
      failed = String(error);
      field.value = String(current);
    }
  }

  async function confirm(days: number) {
    asked = null;
    await changePreferences({ runKeepDays: days });
  }

  function cancel() {
    asked = null;
    field.value = String(current);
  }

  const count = (n: number, what: string) =>
    n === 1 ? `1 ${what}` : `${n} ${what}s`;
</script>

<section class="runs" data-run-retention>
  <h3>Job runs</h3>
  <div class="keep">
    <label for="preference-run-keep-days">Delete job runs after</label>
    <input
      bind:this={field}
      id="preference-run-keep-days"
      name="preference-run-keep-days"
      type="number"
      min="0"
      max={MAX_RUN_KEEP_DAYS}
      step="1"
      value={current}
      onchange={(event) => void choose(event.currentTarget.value)}
    />
    <span>days (0: never)</span>
  </div>
  <p class="hint">
    For the runs of every workspace on this computer. The newest run of each
    saved job and of each schedule stays, whatever its age.
  </p>
  {#if asked}
    {@const { days, runs } = asked}
    <div class="question" role="alert" data-run-retention-question={runs}>
      <p>
        Keeping runs for {count(days, "day")} deletes {count(runs, "run")} now, with
        everything the devices printed in {runs === 1 ? "it" : "them"}. This
        cannot be undone.
      </p>
      <div class="actions">
        <button
          type="button"
          data-run-retention-confirm
          onclick={() => void confirm(days)}>Delete {count(runs, "run")}</button
        >
        <button type="button" data-run-retention-cancel onclick={cancel}
          >Cancel</button
        >
      </div>
    </div>
  {/if}
  {#if failed}
    <p class="problem" role="alert" data-run-retention-error>{failed}</p>
  {/if}
</section>

<style>
  .runs {
    display: grid;
    gap: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  p {
    margin: 0;
    line-height: 1.5;
  }

  .keep,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .keep label {
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .keep input {
    width: 6rem;
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--danger);
  }

  .question {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border-strong);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
</style>
