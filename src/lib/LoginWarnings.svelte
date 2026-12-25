<script lang="ts">
  // What a job's user has to know of its hosts' logins, though they worked
  // (#497): in the job's tab and in the kept run's.
  import { groupedWarnings } from "./jobs";

  let { hosts }: { hosts: { name: string; warnings: string[] | undefined }[] } =
    $props();
</script>

{#each groupedWarnings(hosts) as { warning, names } (warning)}
  <p data-login-warning={names.length}>
    <span class="hosts">{names.join(", ")}:</span>
    {warning}.
  </p>
{/each}

<style>
  p {
    margin: 0;
    color: var(--warning);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .hosts {
    font-weight: var(--weight-semibold);
  }
</style>
