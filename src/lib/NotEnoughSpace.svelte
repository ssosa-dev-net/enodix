<script lang="ts">
  // The question before an upload the device says it has no room for
  // (#167): the numbers. The row stays as a failed upload (nothing was
  // written), which is leaving it; the button that tries anyway is the
  // Files tab's, given as `children`.
  import type { Snippet } from "svelte";
  import { sizeText, type NotEnoughSpace } from "./files";

  interface Props {
    space: NotEnoughSpace;
    children?: Snippet;
  }

  let { space, children }: Props = $props();
</script>

<div class="question" data-transfer-space-question>
  <p>
    The device has <span data-space-free>{sizeText(space.free)}</span> free here
    and the file is <span data-space-needed>{sizeText(space.needed)}</span>. It
    may not fit. Nothing was written.
  </p>
  {@render children?.()}
</div>

<style>
  .question {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--space-1);
  }

  p {
    margin: 0;
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
</style>
