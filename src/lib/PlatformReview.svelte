<script lang="ts">
  // What a platform definition sends and matches (#89): every command and
  // pattern, and whether it is built in or the workspace's. Shown before a
  // definition from the workspace is approved for what is sent out of
  // sight (a job's pre-flight, the backup on login's question).
  import type { PlatformInUse } from "./workspace";

  interface Props {
    platform: PlatformInUse;
  }

  let { platform }: Props = $props();

  const definition = $derived(platform.definition);
  const rows = $derived(
    [
      ["Privilege command", definition.privilegeCommand],
      ["Privilege password question", definition.privilegePrompt],
      ["Paging off", definition.disablePaging],
      ["Show config", definition.showConfig],
      ["Prompt", definition.prompt],
      ["Ignored lines", definition.ignoredLines],
      ["File folder", definition.fileFolder],
    ].filter((row): row is [string, string] => Boolean(row[1])),
  );
</script>

<div class="review" data-platform-review={definition.name}>
  <p class="source" data-platform-source={platform.source}>
    Platform <strong>{definition.name}</strong>:
    {platform.source === "builtIn"
      ? "built in."
      : platform.source === "changed"
        ? "a built-in definition the workspace changes."
        : "the workspace's own definition."}
  </p>
  <dl>
    {#each rows as [label, value] (label)}
      <dt>{label}</dt>
      <dd><code>{value}</code></dd>
    {/each}
  </dl>
</div>

<style>
  .review {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
  }

  .source {
    margin: 0;
  }

  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--space-0-5) var(--space-2);
    margin: 0;
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0;
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
</style>
