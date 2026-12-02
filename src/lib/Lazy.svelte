<script lang="ts" module>
  import type { Component } from "svelte";

  /** What a loader resolves to: a dynamic `import()` of one component. */
  export type Loader<P extends Record<string, any>> = () => Promise<{
    default: Component<P>;
  }>;

  // Components already loaded, by loader: shown at once the next time.
  const cache = new Map<Loader<any>, Component<any>>();
</script>

<script lang="ts" generics="P extends Record<string, any>">
  import { untrack } from "svelte";

  // A view loaded when first shown (#81): its chunk is fetched from the
  // app's own origin by `load`, a module-level function (a new function on
  // every render would load again). Until it is there the view's place
  // shows a quiet "Loading…"; a failed load says so and offers a retry.
  let { load, props = {} as P }: { load: Loader<P>; props?: P } = $props();

  let loaded: Component<P> | undefined = $state(untrack(() => cache.get(load)));
  let failed = $state(false);
  let attempt = $state(0);

  $effect(() => {
    const fetch = load;
    attempt;
    if (cache.has(fetch)) {
      loaded = cache.get(fetch);
      return;
    }
    let cancelled = false;
    failed = false;
    fetch().then(
      (module) => {
        cache.set(fetch, module.default);
        if (!cancelled) loaded = module.default;
      },
      (error) => {
        console.error("A view could not be loaded:", error);
        if (!cancelled) failed = true;
      },
    );
    return () => {
      cancelled = true;
    };
  });
</script>

{#if loaded}
  {@const View = loaded}
  <View {...props} />
{:else if failed}
  <div class="lazy" data-view-failed role="alert">
    <p>This view could not be loaded.</p>
    <button type="button" data-view-retry onclick={() => attempt++}
      >Retry</button
    >
  </div>
{:else}
  <p class="lazy" data-view-loading role="status">Loading…</p>
{/if}

<style>
  .lazy {
    margin: 0;
    padding: var(--space-4);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .lazy p {
    margin: 0 0 var(--space-2);
  }
</style>
