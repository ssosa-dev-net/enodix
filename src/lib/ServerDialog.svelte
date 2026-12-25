<script lang="ts">
  // The frame of a temporary server's panel (#137), TFTP, SFTP or FTP: a dialog
  // over the window with its title and a Close button, closed by Escape or
  // a click beside it unless something is being done.
  import { onMount, type Snippet } from "svelte";
  import { keysFree } from "./keys";
  import { covered, overWindow } from "./overWindow";
  import { policyRule } from "./policy.svelte";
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

  let panel: HTMLElement;

  // Taken from the terminal: to the first field, or to the panel of a server
  // that runs, which has only buttons that end something.
  const takeKeys = () =>
    (panel.querySelector<HTMLElement>("input:not(:disabled)") ?? panel).focus();
  onMount(takeKeys);

  // Again once it was started or stopped: the button for that is gone.
  $effect(() => {
    if (!busy && keysFree() && !covered(panel)) takeKeys();
  });

  function escape() {
    if (!busy) onclose();
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="backdrop"
  use:overWindow={escape}
  onclick={(event) => {
    if (event.target === event.currentTarget && !busy) onclose();
  }}
>
  <div
    class="panel"
    bind:this={panel}
    role="dialog"
    tabindex="-1"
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
    {#if policyRule("temporary_servers") === "forbidden"}
      <p class="note" data-held="temporary_servers">
        Your organisation does not allow the temporary servers.
      </p>
    {/if}
    {@render children()}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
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

  .note {
    margin: 0;
    color: var(--muted);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }
</style>
