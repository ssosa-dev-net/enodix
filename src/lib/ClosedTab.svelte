<script lang="ts">
  // What a restored tab shows (#104): its closed bar. Nothing connected by
  // itself; the one button does, for this tab alone, so a production host
  // is named by the tab that reconnects it.
  import { onMount } from "svelte";
  import type { Environment } from "./workspace";

  interface Props {
    /** The host's name. */
    name: string;
    /** The host's address, shown beside the name; null: none. */
    address: string | null;
    environment: Environment | null;
    /** Whether it holds the keys now: its button then has the focus. */
    focused: boolean;
    onconnect: () => void;
  }

  let { name, address, environment, focused, onconnect }: Props = $props();

  let button: HTMLButtonElement;
  const production = $derived(environment === "production");

  // Taken from the terminal's place so that the keys land here, except on a
  // production host: one Enter must not connect it, only a press that names
  // it.
  onMount(() => {
    if (focused && !production) button.focus();
  });
</script>

<div class="closed" data-closed-tab data-environment={environment ?? undefined}>
  <div class="bar">
    <span class="dot" aria-hidden="true"></span>
    <span class="name">{name}</span>
    {#if address}<span class="address">{address}</span>{/if}
    {#if production}<span class="production">Production</span>{/if}
    <span class="state">Closed</span>
  </div>
  <div class="body">
    <p>
      This tab was open when the app last ran. It is not connected: nothing
      reconnects by itself{production
        ? ", and a production host only here"
        : ""}.
    </p>
    <button
      type="button"
      data-closed-connect
      bind:this={button}
      onclick={onconnect}
      >{production ? `Connect ${name} (production)` : "Connect"}</button
    >
  </div>
</div>

<style>
  .closed {
    height: 100%;
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    background: var(--terminal);
    color: var(--text);
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-3);
    background: var(--surface);
    border-bottom: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  .dot {
    width: 0.5rem;
    height: 0.5rem;
    border-radius: 50%;
    background: var(--state-disconnected);
  }

  .name {
    font-weight: var(--weight-semibold);
  }

  .address,
  .state {
    color: var(--muted);
  }

  .state {
    margin-left: auto;
  }

  .production {
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-sm);
    background: var(--env-production-bg);
    color: var(--env-production-text);
    font-size: var(--text-xs);
  }

  .body {
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--space-3);
    padding: var(--space-4);
    text-align: center;
  }

  p {
    margin: 0;
    max-width: 28rem;
    color: var(--muted);
    font-size: var(--text-sm);
  }
</style>
