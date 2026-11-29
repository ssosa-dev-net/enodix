<script lang="ts">
  // For the tests only: the Hosts view's tree in a scroller of a given
  // height, with the filter tracking `App` sets up (`trackFilterView`).
  import HostTree from "../lib/HostTree.svelte";
  import { trackFilterView } from "../lib/inventory.svelte";
  import type { Folder } from "../lib/workspace";

  interface Props {
    tree: Folder;
    /** The scroller's height, in pixels (jsdom lays nothing out). */
    height: number;
  }

  let { tree, height }: Props = $props();
  let scroller = $state<HTMLElement>();
  /** The scroller once its height and position are given. */
  let ready = $state<HTMLElement>();

  trackFilterView();

  // jsdom has no layout: the scroller's height and scroll position are
  // given here, as a webview would have them.
  $effect(() => {
    const element = scroller;
    if (!element) return;
    let top = 0;
    Object.defineProperty(element, "clientHeight", {
      configurable: true,
      get: () => height,
    });
    Object.defineProperty(element, "scrollTop", {
      configurable: true,
      get: () => top,
      set: (value: number) => {
        top = Math.max(0, value);
      },
    });
    ready = element;
  });
</script>

<nav bind:this={scroller} data-test-scroller>
  <HostTree {tree} scroller={ready} onconnect={() => {}} ondetails={() => {}} />
</nav>
