<script lang="ts">
  // Asked once before a snippet of the workspace runs in a shell on this
  // computer, over that shell's pane alone (as the paste confirmation).
  import { onMount } from "svelte";
  import { onEscape } from "./keys";
  import { focusUncovered } from "./overWindow";
  import type { LocalSnippetQuestion } from "./workspace";

  interface Props {
    question: LocalSnippetQuestion;
    /** The shell's name. */
    target: string;
    onrun: () => void;
    oncancel: () => void;
  }

  let { question, target, onrun, oncancel }: Props = $props();

  let cancel: HTMLButtonElement;

  // Taken from the terminal; Enter by reflex cancels.
  onMount(() => focusUncovered(cancel));

  const onkeydown = onEscape(() => oncancel());
</script>

<div
  class="overlay"
  role="alertdialog"
  aria-labelledby="snippet-here-title"
  tabindex="-1"
  {onkeydown}
>
  <form
    class="question-card"
    data-snippet-here={question.name}
    onsubmit={(event) => {
      event.preventDefault();
      onrun();
    }}
  >
    <h2 id="snippet-here-title">Run {question.name} on this computer?</h2>
    <p>
      {target} is a shell on this computer, not a device: what this snippet of the
      workspace sends runs here, as you. Check it if someone else can change the workspace.
    </p>
    <pre data-snippet-here-text>{question.lines.join("\n")}</pre>
    <p class="muted">You are asked again only if the snippet changes.</p>
    <div class="actions">
      <button
        type="button"
        data-snippet-here-answer="cancel"
        data-card-keys
        bind:this={cancel}
        onclick={oncancel}>Cancel</button
      >
      <button type="submit" data-snippet-here-answer="run">Run here</button>
    </div>
  </form>
</div>

<style>
  .overlay {
    z-index: 3;
    padding: var(--space-4);
  }

  /* Only the text gives way when the card is short. */
  .question-card {
    width: min(36rem, 100%);
    max-height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2-5);
  }

  .question-card > * {
    flex: none;
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .muted {
    color: var(--muted);
  }

  .question-card > pre {
    flex: 0 1 auto;
    margin: 0;
    min-height: 2.5rem;
    max-height: 16rem;
    overflow: auto;
    padding: var(--space-2);
    background: var(--terminal);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
