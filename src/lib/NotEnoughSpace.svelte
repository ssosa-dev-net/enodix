<script lang="ts">
  // The question before an upload the device says it has no room for
  // (#167): the numbers. The row stays as a failed upload (nothing was
  // written), which is leaving it; the button that tries anyway is the
  // Files tab's, given as `children`.
  import type { Snippet } from "svelte";
  import { sizeTexts, type NotEnoughSpace } from "./files";

  interface Props {
    space: NotEnoughSpace;
    /** A part of the upload was kept on the device (a resumed upload): the
     * numbers are for the rest. */
    kept?: boolean;
    children?: Snippet;
  }

  let { space, kept = false, children }: Props = $props();
  const [free, needed] = $derived(sizeTexts(space.free, space.needed));
</script>

<div class="question" data-transfer-space-question>
  <p>
    The device has <span data-space-free>{free}</span> free here and
    {kept ? "the rest of the file is" : "the file is"}
    <span data-space-needed>{needed}</span>. It may not fit.
    {kept
      ? "Nothing more was sent; the part already there was kept."
      : "Nothing was written."}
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
