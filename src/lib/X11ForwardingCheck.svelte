<script lang="ts">
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { giveToCard } from "./keys";
  import { throughText, type X11Decision, type X11Question } from "./session";

  import { visible, visibleName } from "./visible";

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

  const where = $derived(visible(`${question.host} port ${question.port}`));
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
    class="question-card"
    bind:this={card}
    data-card-held={hold.held || undefined}
    {@attach hold.guard}
    role="dialog"
    aria-label="Show this device's windows here?"
    data-x11-question={question.kind}
    tabindex="-1"
    onkeydown={keydown}
  >
    <h2>Show windows from {visibleName(question.name)} on your screen?</h2>
    <p>
      The workspace's settings ask for {question.kind} X11 forwarding with
      <code data-x11-question-where>{where}</code>{throughText(
        question.through,
      )}: the windows of programs you start there open here.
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
  .question-card:focus {
    outline: none;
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
    flex-wrap: wrap;
  }

  button.warning {
    color: var(--warning);
    border-color: var(--warning);
  }
</style>
