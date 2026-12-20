<!--
  The banner of a run started with `--smoke` (#98): only such a run honours
  the test variables (credentials kept in memory or no keychain, web links
  written to a file), so every window says so for the whole run. It never
  takes a click: what is under it stays usable.
-->
<script lang="ts">
  // Nothing to take: the banner's words are the same in every window.
</script>

<div class="smoke-banner" role="status" data-smoke-banner>
  Test run (--smoke): credentials and web links follow the test's settings
</div>

<style>
  .smoke-banner {
    position: fixed;
    top: 0;
    left: 50%;
    transform: translateX(-50%);
    z-index: 30;
    pointer-events: none;
    padding: var(--space-0-5) var(--space-2);
    border: 1px solid var(--warning-border);
    border-top: none;
    border-radius: 0 0 var(--radius-sm) var(--radius-sm);
    background: var(--warning-bg);
    color: var(--warning);
    font-family: var(--font-ui);
    font-size: var(--text-2xs);
    font-weight: var(--weight-semibold);
    white-space: nowrap;
  }
</style>
