<script lang="ts">
  // The free space of the folder shown on the Files tab (#167): what the
  // device says (SFTP's statvfs), or that it does not say. Never a guess.
  import { sizeText, type Space } from "./files";

  interface Props {
    /** Null when the device cannot tell; undefined while not asked yet
     * (nothing is shown). */
    space?: Space | null;
  }

  let { space = undefined }: Props = $props();
</script>

{#if space}
  <p class="space" data-files-space="known">
    <span data-files-space-free>{sizeText(space.free)}</span> free of
    <span data-files-space-total>{sizeText(space.total)}</span>
  </p>
{:else if space === null}
  <p class="space" data-files-space="unknown">
    Free space: the device does not say
  </p>
{/if}

<style>
  .space {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }
</style>
