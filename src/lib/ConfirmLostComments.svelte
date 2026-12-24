<script lang="ts">
  // An edit that would remove comments from the workspace's files, before
  // it is made (#533): it names them, and saves nothing unless told to. It
  // can come up over the dialog or the form the edit was made in, which it
  // leaves as it is.
  import { onMount } from "svelte";
  import { lostWords, type LostComments } from "./lostComments.svelte";

  interface Props {
    lost: LostComments[];
    onremove: () => void;
    oncancel: () => void;
  }

  let { lost, onremove, oncancel }: Props = $props();

  let cancel: HTMLButtonElement;

  const one = $derived(lost.length === 1 && lost[0].comments.length === 1);

  // Enter by reflex keeps the comments. The focus goes back to what had it.
  onMount(() => {
    const before = document.activeElement;
    cancel.focus();
    return () => {
      if (before instanceof HTMLElement) before.focus();
    };
  });

  // Caught before the dialog below sees it, which would close too.
  function onkeydowncapture(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    oncancel();
  }
</script>

<svelte:window {onkeydowncapture} />

<div
  class="backdrop"
  role="dialog"
  aria-modal="true"
  aria-labelledby="lost-comments-title"
  aria-describedby="lost-comments-why"
  data-lost-comments
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      onremove();
    }}
  >
    <h2 id="lost-comments-title">Remove {lostWords(lost)}?</h2>
    <p id="lost-comments-why">
      This change cannot be saved without removing {one ? "it" : "them"}.
      Nothing has been saved yet.
    </p>
    <ul>
      {#each lost as { file, comments } (file)}
        {#if lost.length > 1}<li class="file">{file}</li>{/if}
        {#each comments as comment, index (index)}
          <li><code>{comment}</code></li>
        {/each}
      {/each}
    </ul>
    <div class="actions">
      <button
        type="button"
        data-lost-comments-answer="cancel"
        bind:this={cancel}
        onclick={oncancel}>Cancel</button
      >
      <button type="submit" data-lost-comments-answer="remove"
        >Save and remove {one ? "it" : "them"}</button
      >
    </div>
  </form>
</div>

<style>
  /* Above the dialogs an edit is made in, below the unlock screen. */
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
  }

  form {
    width: min(28rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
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

  ul {
    display: grid;
    gap: var(--space-1);
    max-height: 12rem;
    margin: 0;
    padding: var(--space-2) var(--space-3);
    overflow-y: auto;
    list-style: none;
    font-size: var(--text-xs);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }

  .file {
    color: var(--muted);
  }

  code {
    font-family: var(--font-mono);
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
