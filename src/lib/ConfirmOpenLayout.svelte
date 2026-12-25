<script lang="ts">
  // Opening a kept layout replaces this window's tabs (#104). Files tabs with
  // transfers running or text not saved are asked about first (#538), and so
  // is a tab whose form is not saved.
  import { onMount } from "svelte";
  import { transfersText, unsavedEditsText } from "./fileTransfers.svelte";
  import { overWindow } from "./overWindow";

  interface Props {
    /** The layout's name; null: the one of the last run. */
    layout: string | null;
    /** How many transfers the Files tabs have running or waiting (#106). */
    transfers: number;
    /** How many Files tabs hold edited text not saved (#167). */
    edits: number;
    /** The forms in other tabs with something typed that is not saved. */
    forms: string[];
    onopen: () => void;
    oncancel: () => void;
  }

  let { layout, transfers, edits, forms, onopen, oncancel }: Props = $props();

  let cancel: HTMLButtonElement;

  const typed = $derived(forms.join(" and "));

  // Enter by reflex keeps the tabs.
  onMount(() => cancel.focus());
</script>

<div
  class="backdrop"
  use:overWindow={oncancel}
  role="dialog"
  aria-modal="true"
  aria-labelledby="confirm-layout-title"
  data-confirm-layout
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      oncancel();
    }}
  >
    <h2 id="confirm-layout-title">
      Open {layout === null ? "the last layout" : `the layout ${layout}`}?
    </h2>
    {#if transfers > 0}
      <p data-layout-transfers={transfers}>
        {transfersText(transfers)} in Files tabs {transfers === 1
          ? "is"
          : "are"} running or waiting; opening the layout closes those tabs and cancels
        {transfers === 1 ? "it" : "them"}.
      </p>
    {/if}
    {#if edits > 0}
      <p data-layout-edits={edits}>
        {unsavedEditsText(edits)}; opening the layout closes those tabs and
        drops the text.
      </p>
    {/if}
    {#if forms.length > 0}
      <p data-layout-forms={forms.length}>
        {typed.slice(0, 1).toUpperCase() + typed.slice(1)}
        {forms.length === 1 ? "is" : "are"} not saved; opening the layout closes {forms.length ===
        1
          ? "its tab"
          : "their tabs"} and drops what you typed.
      </p>
    {/if}
    <div class="actions">
      <button type="submit" data-layout-confirm="cancel" bind:this={cancel}
        >Cancel</button
      >
      <button type="button" data-layout-confirm="open" onclick={onopen}
        >Open layout</button
      >
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
  }

  form {
    width: min(26rem, 100%);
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
    overflow-wrap: anywhere;
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
