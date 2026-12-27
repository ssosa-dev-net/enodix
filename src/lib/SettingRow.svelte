<script lang="ts">
  // One setting (Settings): its name at the left, its control at the right,
  // and under it what else is to know. In a narrow pane the name stands
  // above. `data-setting` is what the search shows and hides.
  import type { Snippet } from "svelte";

  interface Props {
    label: string;
    /** The id of its control; without one, the name labels no field. */
    for?: string;
    /** More words the search finds it by. */
    words?: string;
    children: Snippet;
  }

  let { label, for: field, words, children }: Props = $props();
</script>

<div class="setting" data-setting data-words={words}>
  {#if field}
    <label class="name" for={field}>{label}</label>
  {:else}
    <span class="name">{label}</span>
  {/if}
  <div class="control">{@render children()}</div>
</div>

<style>
  .setting {
    display: grid;
    gap: var(--space-1);
  }

  .name {
    color: var(--muted);
    line-height: 1.4;
  }

  .control {
    display: grid;
    justify-items: start;
    gap: var(--space-1-5);
    min-width: 0;
  }

  @container settings (min-width: 480px) {
    .setting {
      grid-template-columns: 11rem minmax(0, 1fr);
      column-gap: var(--space-4);
    }

    /* Level with the text in the field beside it. */
    .name {
      padding-top: 5px;
    }
  }
</style>
