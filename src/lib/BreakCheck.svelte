<script lang="ts">
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { focusUncovered } from "./overWindow";
  import type { BreakQuestion } from "./session";

  interface Props {
    /** The sequence to decide on; a new question needs a new component. */
    question: BreakQuestion;
    /** The session's name, such as its host's. */
    target: string;
    /** Yes: for this tab, or always on this computer. */
    onsend: (always: boolean) => void;
    oncancel: () => void;
  }

  let { question, target, onsend, oncancel }: Props = $props();
  // No answer for a moment after the card appears (#350).
  const hold = cardHold();
  const live = $derived(!hold.held);
  const visibleSpaces = $derived(question.shown.replaceAll(" ", "␠"));
  let card: HTMLElement;

  // Taken from the terminal once the buttons work; Enter by reflex sends
  // nothing.
  let focused = false;
  $effect(() => {
    if (!live || focused) return;
    focused = true;
    tick().then(() =>
      focusUncovered(
        card.querySelector<HTMLButtonElement>("[data-break-answer=cancel]"),
      ),
    );
  });

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      oncancel();
    }
  }
</script>

<div
  class="overlay"
  role="dialog"
  aria-labelledby="break-check-title"
  tabindex="-1"
  {onkeydown}
>
  <section
    class="card"
    bind:this={card}
    data-break-check={question.production ? "production" : ""}
    data-card-held={hold.held || undefined}
    {@attach hold.guard}
  >
    <h2 id="break-check-title">Type this break sequence into {target}?</h2>
    <p>
      This session cannot send a break itself. The host's settings say to type
      this text instead, exactly as if you typed it, for the console server to
      turn into a break. Whoever wrote the workspace chose it: send it only if
      it is the one your console server takes. A changed text asks again.
    </p>
    {#if question.production}
      <p class="production" data-break-production>
        This host is marked production.
      </p>
    {/if}
    <dl>
      <dt>
        Text ({question.bytes === 1 ? "1 byte" : `${question.bytes} bytes`},
        each space shown as ␠)
      </dt>
      <dd><code data-break-text>{visibleSpaces}</code></dd>
    </dl>
    <p data-break-scope>
      {#if question.cannotRemember}
        This text is asked about in each tab: {question.cannotRemember}.
      {:else}
        Always send approves this text on this computer, for every host whose
        settings name it.
      {/if}
    </p>
    <div class="actions">
      <button data-break-answer="cancel" disabled={!live} onclick={oncancel}
        >Do not send</button
      >
      <button
        data-break-answer="tab"
        disabled={!live}
        onclick={() => onsend(false)}>Send in this tab</button
      >
      {#if !question.cannotRemember}
        <button
          data-break-answer="always"
          disabled={!live}
          onclick={() => onsend(true)}>Always send</button
        >
      {/if}
    </div>
  </section>
</div>

<style>
  .overlay {
    position: absolute;
    inset: 0;
    z-index: 3;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(30rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .production {
    padding: var(--space-2);
    border-left: 3px solid var(--env-production);
    font-weight: var(--weight-semibold);
  }

  dl {
    margin: 0;
    font-size: var(--text-sm);
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: var(--space-1) 0 0;
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
