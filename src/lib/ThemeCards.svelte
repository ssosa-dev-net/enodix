<script lang="ts" generics="Id extends string">
  // The themes of one kind, each drawn in its own colours: its ground, a
  // prompt, and the colours that carry a meaning in the window.
  interface Props {
    themes: { id: Id; name: string }[];
    /** The theme the others are written over (`themes.css`). */
    base: string;
    name: string;
    label: string;
    chosen: Id;
    onchoose: (id: Id) => void;
  }

  let { themes, base, name, label, chosen, onchoose }: Props = $props();
</script>

<div class="cards" role="radiogroup" aria-label={label} data-palette={base}>
  {#each themes as theme (theme.id)}
    {@const [title, about] = theme.name.split(" (")}
    <label class="card" data-palette={theme.id} title={about?.replace(")", "")}>
      <input
        type="radio"
        class="visually-hidden"
        {name}
        value={theme.id}
        checked={chosen === theme.id}
        onchange={() => onchoose(theme.id)}
      />
      <span class="sample" aria-hidden="true">
        <span class="prompt">core-r1#</span>
        <span class="dots">
          <i style:background="var(--accent)"></i>
          <i style:background="var(--ok)"></i>
          <i style:background="var(--warning)"></i>
          <i style:background="var(--env-production)"></i>
        </span>
      </span>
      <span class="title">{title}</span>
    </label>
  {/each}
</div>

<style>
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(8.5rem, 1fr));
    gap: var(--space-2);
    width: 100%;
  }

  /* The box of the radio out of sight in it, or a focus scrolls the page. */
  .card {
    position: relative;
    display: grid;
    overflow: hidden;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
  }

  .card:hover {
    border-color: var(--control-border);
  }

  .card:has(:checked) {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }

  .card:has(:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  /* The system's contrast themes take both colours and shadows away. */
  @media (forced-colors: active) {
    .card:has(:checked) {
      border: 3px solid Highlight;
    }

    .sample {
      forced-color-adjust: none;
    }
  }

  .sample {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2);
    background: var(--terminal);
    color: var(--text);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .dots {
    display: flex;
    gap: var(--space-1);
  }

  .dots i {
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
  }

  .title {
    padding: var(--space-1) var(--space-2);
    font-size: var(--text-xs);
  }
</style>
