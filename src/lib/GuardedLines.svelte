<script lang="ts">
  // The lines a question asks about because they run a command that takes
  // a device down (#120): each named, with the command it matched. Shown
  // in the paste question, the steps question and a job's pre-flight.
  import type { GuardedLine } from "./paste";
  import { visible } from "./visible";

  interface Props {
    lines: GuardedLine[];
  }

  let { lines }: Props = $props();

  /** The commands they match, each once: named above the list, which may
   * scroll, so the card always says what can take a device down (#255). */
  const commands = $derived([...new Set(lines.map((hit) => hit.command))]);
</script>

<div class="guarded" role="note" data-guarded={lines.length}>
  <p class="warning" data-guarded-commands={commands.join(", ")}>
    {lines.length === 1 ? "This line runs" : `These ${lines.length} lines run`} a
    command that can take a device down or cut off its traffic ({commands.join(
      ", ",
    )}):
  </p>
  <ul>
    {#each lines as hit, index (index)}
      <li data-guarded-line={hit.number} data-guarded-source={hit.source}>
        <code>{visible(hit.line)}</code>
        <span class="muted"
          >line {hit.number}{#if hit.sessions.length > 0}, to {hit.sessions.join(
              ", ",
            )}{/if}; matches {hit.command}{#if hit.source === "workspace"}
            (added by the workspace){/if}</span
        >
        {#if hit.note}
          <span class="note" data-guarded-note>{hit.note}</span>
        {/if}
      </li>
    {/each}
  </ul>
</div>

<style>
  .guarded {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-2);
    border: 1px solid var(--env-production);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
  }

  .warning {
    color: var(--env-production-text);
    font-weight: var(--weight-semibold);
  }

  ul {
    margin: 0;
    padding-left: var(--space-4);
    max-height: 6rem;
    overflow: auto;
  }

  code {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .note {
    display: block;
  }

  .muted {
    margin-left: var(--space-1-5);
    color: var(--muted);
  }
</style>
