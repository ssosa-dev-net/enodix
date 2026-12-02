<script lang="ts" module>
  import type { Component } from "svelte";

  /** What a loader resolves to: a dynamic `import()` of one component. */
  export type Loader = () => Promise<{ default: Component<any> }>;
</script>

<script lang="ts">
  // A view loaded when first shown (#81): its chunk is fetched from the
  // app's own origin by `load`, a module-level function (a new function on
  // every render would load again). Until it is there the view's place
  // shows a quiet "Loading…".
  let { load, props = {} }: { load: Loader; props?: Record<string, unknown> } =
    $props();

  let loaded: Component<any> | undefined = $state();
  let failed = $state(false);

  $effect(() => {
    const fetch = load;
    let cancelled = false;
    failed = false;
    fetch().then(
      (module) => {
        if (!cancelled) loaded = module.default;
      },
      () => {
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
{:else}
  <p class="lazy" data-view-loading role="status">
    {failed ? "This view could not be loaded." : "Loading…"}
  </p>
{/if}

<style>
  .lazy {
    margin: 0;
    padding: var(--space-4);
    color: var(--muted);
    font-size: var(--text-sm);
  }
</style>
