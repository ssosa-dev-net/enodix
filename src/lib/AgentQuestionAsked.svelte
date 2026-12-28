<script lang="ts">
  // One question of a program outside every job of the app (#95), as
  // `AgentQuestionCard` shows them one at a time. Like every question card
  // it takes no answer for a moment after it appears (#350).
  import { cardHold } from "./cardHold.svelte";
  import type { AgentQuestion } from "./credentials";
  import { inventory } from "./inventory.svelte";
  import { visible } from "./visible";

  interface Props {
    /** The question; a new question needs a new component (`{#key}`). */
    question: AgentQuestion;
    /** How many wait for an answer, this one included. */
    count: number;
    onanswer: (question: AgentQuestion, allow: boolean) => void;
  }

  let { question, count, onanswer }: Props = $props();
  const hold = cardHold();

  const workspaceName = $derived(
    inventory.workspace?.root.split(/[\\/]/).filter(Boolean).pop() ?? null,
  );
</script>

<div
  class="question"
  role="alertdialog"
  aria-labelledby={`agent-question-${question.id}`}
  data-agent-question={question.id}
  data-card-held={hold.held || undefined}
  {@attach hold.guard}
>
  <p class="title" id={`agent-question-${question.id}`}>
    A program not started by the app asks for a login{#if count > 1}
      <span class="count" data-agent-question-count>{`(1 of ${count})`}</span
      >{/if}
  </p>
  <div class="body">
    <p class="label">Asking</p>
    <p class="program" dir="ltr" data-agent-question-program>
      {visible(question.program)}{#if question.process !== null}
        <span class="pid">{` (process ${question.process})`}</span>{/if}
    </p>
    {#if question.caller && question.caller !== question.program}
      <p class="label">Started by, as the system reports it</p>
      <p class="program" dir="ltr" data-agent-question-caller>
        {visible(question.caller)}{#if question.callerProcess !== null}
          <span class="pid">{` (process ${question.callerProcess})`}</span>{/if}
      </p>
    {/if}
    <p class="detail">
      It asks for the {question.kind === "profile"
        ? "credential profile"
        : "secret"}
      <strong>{visible(question.name)}</strong> of the open workspace{workspaceName
        ? ` (${visible(workspaceName)})`
        : ""}.
    </p>
    <p class="hint" data-agent-question-covers>
      A yes hands it a key that answers its later requests with no question: a
      script that uses the enodix Python package keeps it while it runs,
      <code>enodix-cli</code> run by hand asks each time. The key holds in this
      workspace until you take it back (Logins), the app closes, or 8 hours
      pass. Allow it only if you started it yourself, for example
      <code>enodix-cli</code> or a Nornir script in a terminal. It never gets another
      workspace's logins.
    </p>
  </div>
  <div class="actions">
    <button
      type="button"
      data-agent-question-refuse
      disabled={hold.held}
      onmousedown={(event) => event.preventDefault()}
      onclick={() => onanswer(question, false)}>Refuse</button
    >
    <button
      type="button"
      data-agent-question-allow
      disabled={hold.held}
      onmousedown={(event) => event.preventDefault()}
      onclick={() => onanswer(question, true)}>Allow</button
    >
  </div>
</div>

<style>
  .question {
    position: fixed;
    right: 1rem;
    top: 3rem; /* below the top bar */
    z-index: 13;
    width: min(28rem, calc(100% - 2rem));
    max-height: calc(100% - 6rem);
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    gap: var(--space-1-5);
    padding: var(--space-3) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--danger);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .body {
    min-height: 0;
    overflow: auto;
    display: grid;
    gap: var(--space-1);
  }

  .label {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .program {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    unicode-bidi: isolate;
    direction: ltr;
  }

  .count,
  .pid {
    color: var(--muted);
  }

  .hint {
    color: var(--muted);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
