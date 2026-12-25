<script lang="ts">
  // The card over the terminal area about kept layouts (#104): the layout of
  // the last run on offer, and, once one is restored, the tabs still closed
  // with the one action that connects all but the production hosts. A
  // session window shows it for its own closed tabs (#233), with no offer.

  interface Props {
    /** The layout on offer; null: none. */
    offer: {
      tabs: number;
      panes: number;
      windows: number;
      names: string[];
    } | null;
    /** Restored tabs still closed, and how many of them "Connect all"
     * reaches (no production host). */
    closed: number;
    reconnectable: number;
    onrestore?: () => void;
    ondismiss?: () => void;
    onconnectall: () => void;
    /** Laid out as a row of the window, not as a card over it. */
    row?: boolean;
  }

  let {
    offer,
    closed,
    reconnectable,
    onrestore,
    ondismiss,
    onconnectall,
    row = false,
  }: Props = $props();

  const names = $derived(
    offer
      ? offer.names.length > 4
        ? `${offer.names.slice(0, 4).join(", ")} and ${offer.names.length - 4} more`
        : offer.names.join(", ")
      : "",
  );
  const production = $derived(closed - reconnectable);
</script>

{#if offer}
  <div class="card" role="region" aria-label="Last layout" data-layout-offer>
    <p>
      Last time: {offer.tabs}
      {offer.tabs === 1 ? "tab" : "tabs"} in {offer.panes}
      {offer.panes === 1 ? "pane" : "panes"}{names
        ? ` (${names})`
        : ""}{offer.windows > 0
        ? `, with ${offer.windows} session ${offer.windows === 1 ? "window" : "windows"}`
        : ""}. Nothing connects until you say so.
    </p>
    <div class="actions">
      <button type="button" data-layout-dismiss onclick={ondismiss}
        >Not now</button
      >
      <button type="button" data-layout-restore onclick={onrestore}
        >Restore layout</button
      >
    </div>
  </div>
{:else if closed > 0}
  <div
    class="card"
    class:row
    role="region"
    aria-label="Closed tabs"
    data-closed-tabs
  >
    <p>
      {closed}
      {closed === 1 ? "tab is" : "tabs are"} closed.
      {#if production > 0}
        {production} production {production === 1 ? "host" : "hosts"} connect{production ===
        1
          ? "s"
          : ""} one by one, from {production === 1 ? "its" : "their"} own {production ===
        1
          ? "tab"
          : "tabs"}.
      {/if}
    </p>
    {#if reconnectable > 0}
      <div class="actions">
        <button type="button" data-connect-all onclick={onconnectall}
          >Connect all ({reconnectable})</button
        >
      </div>
    {/if}
  </div>
{/if}

<style>
  .card {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
    display: grid;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  .card.row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 0;
    border-top: 1px solid var(--border);
    border-radius: 0;
    box-shadow: none;
  }

  p {
    margin: 0;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
