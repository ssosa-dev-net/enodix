<script lang="ts">
  // What is wrong with the organisation's policy (#176): a card among the
  // bottom notices that stays until it is put right, so it has no Dismiss.
  // It folds to its title, to leave the terminal under it free; a new
  // notice unfolds it.
  import { policy } from "./policy.svelte";

  const notices = $derived(policy.view?.report.notices ?? []);
  const said = $derived(notices.join("\n"));
  /** The notices that were folded away. */
  let folded = $state<string | null>(null);
  const open = $derived(folded !== said);
  const uid = $props.id();
</script>

{#if notices.length > 0}
  <aside class="notice" role="alert" data-policy-notice={notices.length}>
    <div class="head">
      <p class="title">Your organisation's policy</p>
      <button
        type="button"
        class="compact"
        data-policy-notice-fold
        aria-expanded={open}
        aria-controls="{uid}-notices"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (folded = open ? said : null)}
        >{open ? "Show less" : "Show more"}</button
      >
    </div>
    <div id="{uid}-notices" class="said" hidden={!open}>
      {#each notices as notice (notice)}
        <p data-policy-notice-text>{notice}</p>
      {/each}
    </div>
  </aside>
{/if}

<style>
  .notice {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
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

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
  }

  .said {
    display: grid;
    gap: var(--space-1-5);
    color: var(--muted);
  }

  .said[hidden] {
    display: none;
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font-weight: var(--weight-semibold);
  }
</style>
