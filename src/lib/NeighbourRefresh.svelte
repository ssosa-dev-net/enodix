<script lang="ts">
  // The Preferences view's neighbour list section (#684): whether this
  // computer brings the list up to date by itself. Off as it starts; on,
  // it still changes nothing in the workspace.
  import { changePreferences, preferences } from "./preferences.svelte";

  const current = $derived(preferences.current.neighbourRefreshHours);

  /** The choices, in hours; what the file holds besides stays offered. */
  const CHOICES = [0, 4, 12, 24, 72, 168];
  const choices = $derived(
    CHOICES.includes(current)
      ? CHOICES
      : [...CHOICES, current].sort((a, b) => a - b),
  );

  function words(hours: number): string {
    if (hours === 0) return "Off: only when you start a search";
    if (hours % 24 !== 0)
      return hours === 1 ? "Every hour" : `Every ${hours} hours`;
    return hours === 24 ? "Every day" : `Every ${hours / 24} days`;
  }
</script>

<section class="refresh" data-neighbour-refresh={current}>
  <h3>Neighbour list</h3>
  <div class="row">
    <label for="preference-neighbour-refresh">Refresh by itself</label>
    <select
      id="preference-neighbour-refresh"
      name="preference-neighbour-refresh"
      value={String(current)}
      onchange={(event) =>
        void changePreferences({
          neighbourRefreshHours: Number(event.currentTarget.value),
        })}
    >
      {#each choices as hours (hours)}
        <option value={String(hours)}>{words(hours)}</option>
      {/each}
    </select>
  </div>
  <p class="hint">
    While the app is open, logs in again to the hosts you already searched for
    neighbours and renews the list; production hosts are left out. It never
    adds, moves or changes a host: only you do, from the list. For this computer
    only, whatever workspace is open.
  </p>
</section>

<style>
  .refresh {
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

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .row label {
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .hint {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }
</style>
