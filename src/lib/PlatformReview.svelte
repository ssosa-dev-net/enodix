<script lang="ts">
  // What a platform definition sends and matches (#89): every command and
  // pattern, and whether it is built in or the workspace's. Shown before a
  // definition from the workspace is approved for what is sent out of
  // sight (a job's pre-flight, the backup on login's question). For a
  // built-in definition the workspace changes, each value it changes says
  // what the built-in one is, cleared ones included. Invisible and bidi
  // characters are written out (`visible`).
  import { visible } from "./visible";
  import type { PlatformDefinition, PlatformInUse } from "./workspace";

  interface Props {
    platform: PlatformInUse;
  }

  let { platform }: Props = $props();

  const FIELDS: [string, keyof PlatformDefinition][] = [
    ["Privilege command", "privilegeCommand"],
    ["Privilege password question", "privilegePrompt"],
    ["Paging off", "disablePaging"],
    ["Show config", "showConfig"],
    ["Prompt", "prompt"],
    ["Ignored lines", "ignoredLines"],
    ["Error patterns", "errorPatterns"],
    ["Pager", "pagerPattern"],
    ["Quiet time (s)", "quietTimeout"],
    ["Longest command (s)", "commandTimeout"],
    ["Checksum command", "checksumCommand"],
    ["Checksum", "checksumAlgorithm"],
    ["File folder", "fileFolder"],
    // Only adds to what the app always guards (#120).
    ["Guarded commands (added)", "guardedCommands"],
    ["Username question", "usernamePrompt"],
    ["Password question", "passwordPrompt"],
    ["Logout command", "logoutCommand"],
    ["Free space command", "freeSpaceCommand"],
    ["Secret patterns", "secretPatterns"],
    ["End of a configuration", "configEnd"],
    ["Least configuration lines", "configMinLines"],
  ];

  const definition = $derived(platform.definition);
  const rows = $derived(
    FIELDS.map(([label, key]) => {
      const value = (definition[key] as string | null) || null;
      const builtIn = platform.builtIn
        ? (platform.builtIn[key] as string | null) || null
        : null;
      return {
        label,
        key,
        value,
        // Only for a changed definition, where the value differs.
        builtIn: platform.builtIn && builtIn !== value ? builtIn : null,
        changed: Boolean(platform.builtIn) && builtIn !== value,
      };
    }).filter((row) => row.value !== null || row.changed),
  );
</script>

<div class="review" data-platform-review={definition.name}>
  <p class="source" data-platform-source={platform.source}>
    Platform <strong>{visible(definition.name)}</strong>:
    {platform.source === "builtIn"
      ? "built in."
      : platform.source === "changed"
        ? "a built-in definition the workspace changes."
        : "the workspace's own definition."}
  </p>
  <dl>
    {#each rows as row (row.key)}
      <dt>{row.label}</dt>
      <dd data-platform-field={row.key} data-platform-changed={row.changed}>
        {#if row.value !== null}
          <code>{visible(row.value)}</code>
        {:else}
          <span class="cleared">cleared by the workspace</span>
        {/if}
        {#if row.changed}
          <span class="built-in" data-platform-built-in
            >{row.builtIn !== null
              ? "built in:"
              : "(not set in the built-in one)"}
            {#if row.builtIn !== null}<code>{visible(row.builtIn)}</code
              >{/if}</span
          >
        {/if}
      </dd>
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

  dd[data-platform-changed="true"] {
    color: var(--warning);
  }

  .built-in {
    display: block;
    color: var(--muted);
  }

  .cleared {
    font-style: italic;
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
</style>
