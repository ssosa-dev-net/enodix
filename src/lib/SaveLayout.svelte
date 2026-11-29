<script lang="ts">
  // The name a layout is saved under (#104).
  import { onMount } from "svelte";

  interface Props {
    /** Names already saved: saving one again replaces it. */
    taken: string[];
    /** Why the last try failed; null: none. */
    error: string | null;
    onsave: (name: string) => void;
    oncancel: () => void;
  }

  let { taken, error, onsave, oncancel }: Props = $props();

  let name = $state("");
  let field: HTMLInputElement;
  const replaces = $derived(taken.includes(name.trim()));

  onMount(() => field.focus());

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      oncancel();
    }
  }
</script>

<div
  class="backdrop"
  role="dialog"
  tabindex="-1"
  aria-labelledby="save-layout-title"
  data-save-layout
  {onkeydown}
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      onsave(name);
    }}
  >
    <h2 id="save-layout-title">Save this layout</h2>
    <p>
      The tabs, panes and their sizes are kept under a name. Opening it later
      brings the tabs back closed.
    </p>
    <input
      type="text"
      name="layout-name"
      placeholder="Core routers"
      maxlength="80"
      autocomplete="off"
      bind:this={field}
      bind:value={name}
    />
    {#if replaces}<p class="note">A layout with this name is replaced.</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" data-save-layout-cancel onclick={oncancel}
        >Cancel</button
      >
      <button type="submit" data-save-layout-save>Save</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
  }

  form {
    width: min(24rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .note {
    color: var(--muted);
  }

  .error {
    color: var(--danger);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
