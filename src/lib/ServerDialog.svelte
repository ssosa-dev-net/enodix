<script lang="ts">
  // The frame of a temporary server's panel (#137), TFTP, SFTP or FTP: a dialog
  // over the window with its title and a Close button, closed by Escape or
  // a click beside it unless something is being done.
  import type { Snippet } from "svelte";
  import type { ServerMarker } from "./serve";

  interface Props {
    /** The markers' prefix: `data-dialog=<marker>`, `data-<marker>-close`. */
    marker: ServerMarker;
    title: string;
    busy: boolean;
    onclose: () => void;
    children: Snippet;
  }

  let { marker, title, busy, onclose, children }: Props = $props();

  function onwindowkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && !busy) {
      event.preventDefault();
      onclose();
    }
  }
</script>

<svelte:window onkeydown={onwindowkeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="backdrop"
  onclick={(event) => {
    if (event.target === event.currentTarget && !busy) onclose();
  }}
>
  <div
    class="panel"
    role="dialog"
    aria-modal="true"
    aria-labelledby={`${marker}-title`}
    data-dialog={marker}
  >
    <header>
      <h2 id={`${marker}-title`}>{title}</h2>
      <button
        type="button"
        {...{ [`data-${marker}-close`]: "" }}
        onclick={onclose}>Close</button
      >
    </header>
    {@render children()}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 22;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding: 8vh var(--space-4) var(--space-4);
    background: var(--backdrop);
  }

  .panel {
    width: min(48rem, 100%);
    max-height: 84vh;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    overflow: hidden;
    font-size: var(--text-sm);
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }
</style>
