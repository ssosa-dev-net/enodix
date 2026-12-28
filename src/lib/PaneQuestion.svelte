<script lang="ts">
  // The place of a question about one pane's tab: over that pane's body
  // only (#74), so that the other panes stay usable; over them all while the
  // pane is not known.
  import type { Snippet } from "svelte";
  import type { PaneId } from "./layout";
  import type { PaneRect } from "./paneRects.svelte";

  interface Props {
    pane: PaneId | null | undefined;
    /** Where each pane's body is (`PaneRects`). */
    rects: Record<PaneId, PaneRect>;
    children: Snippet;
  }

  let { pane, rects, children }: Props = $props();

  const rect = $derived(pane == null ? undefined : rects[pane]);
</script>

<div
  class="pane-question"
  data-pane-dialog={pane}
  style:left={rect ? `${rect.left}px` : "0"}
  style:top={rect ? `${rect.top}px` : "0"}
  style:width={rect ? `${rect.width}px` : "100%"}
  style:height={rect ? `${rect.height}px` : "100%"}
>
  {@render children()}
</div>

<style>
  .pane-question {
    position: absolute;
    z-index: 5;
    min-width: 0;
    min-height: 0;
  }
</style>
