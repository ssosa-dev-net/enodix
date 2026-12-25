<script lang="ts">
  // What changed on disk while it was edited here (#521): both sides, and
  // the choice between them. It stands above the form it is about, which
  // keeps the user's version; nothing is saved over the other until they
  // choose.
  import Button from "./Button.svelte";
  import { visible } from "./visible";

  interface Change {
    /** Names it to `onchoose`. */
    id: string;
    /** What it is, above its values; null: `title` says it. */
    label: string | null;
    /** Its values that differ, each with its own name if it has several. */
    values: { label: string | null; mine: string; theirs: string }[];
  }

  interface Props {
    title: string;
    changes: Change[];
    /** What "Keep mine" does, where that is not up to a Save button. */
    keepTitle?: string;
    onchoose: (id: string, keep: "mine" | "theirs") => void;
  }

  let {
    title,
    changes,
    keepTitle = "Keep what is in the form; Save writes it over the version on disk",
    onchoose,
  }: Props = $props();

  const linesOf = (text: string) =>
    visible(text)
      .replace(/\r?\n$/, "")
      .split(/\r\n|\n|\r/);

  /** The lines of `text`, each with whether `other` has it too. */
  function lines(text: string, other: string) {
    const shared = new Set(linesOf(other));
    return linesOf(text).map((line) => ({ line, differs: !shared.has(line) }));
  }

  /** Whether both sides show the same lines, so that none is marked. */
  const noneMarked = (mine: string, theirs: string) =>
    ![...lines(mine, theirs), ...lines(theirs, mine)].some((l) => l.differs);
</script>

{#snippet side(name: string, text: string, other: string)}
  <div class="side">
    <span class="name">{name}</span>
    <!-- prettier-ignore -->
    <pre>{#each lines(text, other) as { line, differs }, index (index)}<span
      class:differs>{line}</span>{"\n"}{/each}</pre>
  </div>
{/snippet}

<section role="alert" data-changed-on-disk>
  <p>{visible(title)}</p>
  <ul>
    {#each changes as change (change.id)}
      <li data-changed-entry={change.id}>
        {#if change.label !== null}<strong>{visible(change.label)}</strong>{/if}
        {#each change.values as value, index (index)}
          {#if value.label !== null}<span class="label">{value.label}</span
            >{/if}
          <div class="sides">
            {@render side("Yours", value.mine, value.theirs)}
            {@render side("On disk", value.theirs, value.mine)}
          </div>
          {#if noneMarked(value.mine, value.theirs)}
            <span class="label" data-changed-unmarked
              >Both have the same lines: their order, how often they repeat or
              the line breaks differ.</span
            >
          {/if}
        {/each}
        <div class="actions">
          <Button
            size="compact"
            data-changed-keep="mine"
            title={keepTitle}
            onclick={() => onchoose(change.id, "mine")}>Keep mine</Button
          >
          <Button
            size="compact"
            data-changed-keep="theirs"
            title="Drop what is in the form for the version on disk"
            onclick={() => onchoose(change.id, "theirs")}>Take theirs</Button
          >
        </div>
      </li>
    {/each}
  </ul>
</section>

<style>
  section {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
    font-size: var(--text-sm);
    background: var(--warning-bg);
    border-bottom: 1px solid var(--warning-border);
  }

  p {
    margin: 0;
    color: var(--warning);
    overflow-wrap: anywhere;
  }

  ul {
    display: grid;
    gap: var(--space-3);
    margin: 0;
    padding: 0;
    max-height: 40vh;
    overflow-y: auto;
    list-style: none;
  }

  li {
    display: grid;
    gap: var(--space-1);
  }

  .label,
  .name {
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .sides {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-2);
  }

  .side {
    display: grid;
    align-content: start;
    gap: var(--space-1);
  }

  pre {
    max-height: 12rem;
    margin: 0;
    padding: var(--space-1) var(--space-2);
    overflow: auto;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .differs {
    color: var(--warning);
    font-weight: var(--weight-semibold);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
