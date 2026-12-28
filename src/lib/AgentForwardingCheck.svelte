<script lang="ts">
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { giveToCard } from "./keys";
  import {
    throughText,
    type AgentForwardingDecision,
    type AgentForwardingQuestion,
  } from "./session";
  import { visible, visibleName } from "./visible";

  interface Props {
    /** The question; a new question needs a new component. */
    question: AgentForwardingQuestion;
    /** False until the answer can be sent. */
    ready: boolean;
    ondecide: (decision: AgentForwardingDecision) => void;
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
    aria-label="Forward your SSH agent?"
    data-agent-question
    tabindex="-1"
    onkeydown={keydown}
  >
    <h2>Forward your SSH agent to {visibleName(question.name)}?</h2>
    <p>
      The workspace's settings ask to forward your SSH agent to
      <code data-agent-question-where>{where}</code>{throughText(
        question.through,
      )}. While this session is open, anyone with administrator rights on that
      device can use the keys in your agent to log in as you elsewhere.
    </p>
    <p class="hint">
      Forward it only to a device you trust. Your answer stays on this computer;
      the workspace cannot give it.
    </p>
    <div class="actions">
      <button
        data-decision="withoutForwarding"
        disabled={!live}
        onclick={() => ondecide("withoutForwarding")}
      >
        Connect without forwarding
      </button>
      <button
        data-decision="forwardThisSession"
        disabled={!live}
        onclick={() => ondecide("forwardThisSession")}
      >
        Forward for this session
      </button>
      <button
        data-decision="alwaysForward"
        class="warning"
        disabled={!live}
        onclick={() => ondecide("alwaysForward")}
      >
        Always forward to this host
      </button>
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
