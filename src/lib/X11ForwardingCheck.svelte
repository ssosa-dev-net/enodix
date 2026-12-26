<script lang="ts">
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { giveToCard } from "./keys";
  import type { X11Decision, X11Question } from "./session";

  interface Props {
    /** The question; a new question needs a new component. */
    question: X11Question;
    /** False until the answer can be sent. */
    ready: boolean;
    ondecide: (decision: X11Decision) => void;
  }

  let { question, ready, ondecide }: Props = $props();
  // No answer for a moment after the card appears (#350): a double-click
  // on the card before lands nowhere.
  const hold = cardHold();
  const live = $derived(ready && !hold.held);

  const where = $derived(`${question.host} port ${question.port}`);
  let card: HTMLElement;

  // The terminal has focus; take it once the buttons work. The safe answer,
  // connecting without forwarding, has it, so Enter never forwards by
  // accident.
  let focused = false;
  $effect(() => {
    if (!live || focused) return;
    focused = true;
    tick().then(() =>
      giveToCard(
        card.querySelector<HTMLButtonElement>(
          "[data-decision=withoutForwarding]",
        ),
      ),
    );
  });

  // Escape is the default answer.
  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || !live) return;
    event.preventDefault();
    event.stopPropagation();
    ondecide("withoutForwarding");
  }
</script>

<div class="overlay">
  <div
    class="card"
    bind:this={card}
    data-card-held={hold.held || undefined}
    {@attach hold.guard}
    role="dialog"
    aria-label="Show this device's windows here?"
    data-x11-question={question.kind}
    tabindex="-1"
    onkeydown={keydown}
  >
    <h2>Show windows from {question.name} on your screen?</h2>
    <p>
      The workspace's settings ask for {question.kind} X11 forwarding with
      <code data-x11-question-where>{where}</code>: the windows of programs you
      start there open here.
    </p>
    {#if question.kind === "limited"}
      <p data-x11-allows>
        While this session is open, anyone with administrator rights on that
        device can read what you copy, take over your keyboard, cover the screen
        and read the titles of your windows. They cannot see into your other
        windows or type into them.
      </p>
    {:else}
      <p data-x11-allows class="danger">
        Full has no limits. While this session is open, anyone with
        administrator rights on that device can watch your screen and what you
        type, and type into your windows: on a Linux desktop with X11 that means
        running programs as you, and what they change stays after the session
        ends. On Windows it is the X server's own windows and your clipboard.
      </p>
    {/if}
    <p class="hint">
      Allow it only for a device you trust. Your answer stays on this computer;
      the workspace cannot give it.
    </p>
    <div class="actions">
      <button
        data-decision="withoutForwarding"
        disabled={!live}
        onclick={() => ondecide("withoutForwarding")}
      >
        Connect without windows
      </button>
      <button
        data-decision="forwardThisSession"
        class:warning={question.kind === "full"}
        disabled={!live}
        onclick={() => ondecide("forwardThisSession")}
      >
        Allow for this session
      </button>
      {#if question.kind === "limited"}
        <button
          data-decision="alwaysForward"
          class="warning"
          disabled={!live}
          onclick={() => ondecide("alwaysForward")}
        >
          Always allow for this host
        </button>
      {/if}
    </div>
  </div>
</div>

<style>
  .overlay {
    position: absolute;
    inset: 0;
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

  .card:focus {
    outline: none;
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

  .hint {
    color: var(--muted);
  }

  .danger {
    color: var(--warning);
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  button.warning {
    color: var(--warning);
    border-color: var(--warning);
  }
</style>
