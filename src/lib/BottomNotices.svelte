<script lang="ts">
  // The notices at the bottom right of the window (#98): the jobs' and
  // windows' bars, the update, credential agent and vault cards and the
  // restore bar. One column lays them out one above the other, so that
  // none covers another's buttons at any window width, however many are
  // up at once. A notice placed here sets no position of its own.
  import type { Snippet } from "svelte";

  let { children }: { children: Snippet } = $props();
</script>

<div class="bottom-notices" data-bottom-notices>
  {@render children()}
</div>

<style>
  /* Above the status line, under dialogs (overWindow.ts) and the palette. The
     column scrolls when the notices outgrow the window; its empty part
     lets clicks through to what is under it. */
  .bottom-notices {
    position: fixed;
    right: var(--space-4);
    bottom: 2.5rem;
    z-index: 19;
    width: min(26rem, calc(100vw - 2 * var(--space-4)));
    max-height: calc(100vh - 6rem);
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    pointer-events: none;
  }

  .bottom-notices > :global(*) {
    flex: none;
    pointer-events: auto;
  }
</style>
