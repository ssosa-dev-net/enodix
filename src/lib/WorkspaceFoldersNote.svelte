<script lang="ts">
  // Where a policy (#176) lets workspaces be opened from; nothing without one.
  import { workspaceFolders } from "./policy.svelte";

  const folders = $derived(workspaceFolders());
</script>

{#if folders}
  <p data-held="workspace_folders">
    Your organisation allows workspaces in these folders only: {folders.join(
      ", ",
    )}
  </p>
{/if}

<style>
  p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
</style>
