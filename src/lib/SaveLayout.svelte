<script lang="ts">
  // The name a layout is saved under (#104).
  import { onMount } from "svelte";
  import { overWindow } from "./overWindow";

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
</script>

<div
  class="window-backdrop"
  use:overWindow={oncancel}
  role="dialog"
  aria-modal="true"
  aria-labelledby="save-layout-title"
  data-save-layout
>
  <form
    class="question-card"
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
  .window-backdrop {
    padding: var(--space-4);
  }

  form {
    width: min(24rem, 100%);
  }

  h2 {
    overflow-wrap: normal;
  }

  .note {
    color: var(--muted);
  }

  .error {
    color: var(--danger);
  }
</style>
