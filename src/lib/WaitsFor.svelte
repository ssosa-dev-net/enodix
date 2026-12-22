<script lang="ts">
  // What the login of a tab without a terminal waits for (#124: a touch of
  // the security key), while it does: a terminal says it in its status line
  // and its pane.
  import Button from "./Button.svelte";

  let {
    text,
    oncancel,
  }: {
    /** In plain words, as the core says it, starting in lower case. */
    text: string;
    /** Gives the login up. */
    oncancel: () => void;
  } = $props();
</script>

<div class="waits" role="status" data-waits-for>
  <span>{text.charAt(0).toUpperCase() + text.slice(1)}.</span>
  <Button data-waits-for-cancel onclick={oncancel}>Cancel</Button>
</div>

<style>
  .waits {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
    padding: var(--space-2);
    background: var(--surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }
</style>
