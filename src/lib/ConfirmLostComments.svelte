<script lang="ts">
  // An edit that would remove comments from the workspace's files, before
  // it is made (#533): it names them, and saves nothing unless told to. It
  // can come up over the dialog or the form the edit was made in, which it
  // leaves as it is.
  import { onMount } from "svelte";
  import { lostWords, type LostComments } from "./lostComments.svelte";
  import { overWindow } from "./overWindow";

  interface Props {
    lost: LostComments[];
    onremove: () => void;
    oncancel: () => void;
  }

  let { lost, onremove, oncancel }: Props = $props();

  let cancel: HTMLButtonElement;

  const one = $derived(lost.length === 1 && lost[0].comments.length === 1);

  // Enter by reflex keeps the comments.
  onMount(() => cancel.focus());
</script>

<div
  class="window-backdrop"
  use:overWindow={oncancel}
  role="dialog"
  aria-modal="true"
  aria-labelledby="lost-comments-title"
  aria-describedby="lost-comments-why"
  data-lost-comments
>
  <form
    class="question-card"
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
  form {
    width: min(28rem, 100%);
    box-shadow: var(--shadow);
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
</style>
