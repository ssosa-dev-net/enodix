<script lang="ts">
  // A program outside every job of the app asks for a login or a secret
  // of the open workspace (#95): it gets nothing before the user's yes.
  // The card names the program by the file the system says it runs (never
  // a name the program gives), its process number, the workspace and what
  // it asks for. One card per program, however often it asks; the answer
  // holds for that program file until the app closes. Nothing is focused
  // and no key answers it: only a click on one of its buttons.
  import { onMount } from "svelte";
  import {
    agentQuestions,
    answerAgentQuestion,
    isMainWindow,
    onAgentQuestion,
    type AgentQuestion,
  } from "./credentials";
  import { inventory } from "./inventory.svelte";

  let questions = $state<AgentQuestion[]>([]);

  const workspaceName = $derived(
    inventory.workspace?.root.split(/[\\/]/).filter(Boolean).pop() ?? null,
  );

  onMount(() => {
    // Asked in the main window only, as the shell sends them there.
    if (!isMainWindow()) return;
    agentQuestions().then(
      (waiting) => (questions = waiting),
      () => {},
    );
    const stop = onAgentQuestion((question) => {
      if (questions.some((each) => each.id === question.id)) return;
      questions = [...questions, question];
    });
    return () => void stop.then((unlisten) => unlisten());
  });

  async function answer(question: AgentQuestion, allow: boolean) {
    questions = questions.filter((each) => each.id !== question.id);
    try {
      await answerAgentQuestion(question.id, allow);
    } catch {
      // Answered already, or the app is closing: nothing to do.
    }
  }
</script>

{#each questions as question (question.id)}
  <div
    class="question"
    role="alertdialog"
    aria-labelledby={`agent-question-${question.id}`}
    data-agent-question={question.id}
  >
    <p class="title" id={`agent-question-${question.id}`}>
      A program not started by the app asks for a login
    </p>
    <p class="program" data-agent-question-program>{question.program}</p>
    <p class="detail">
      {#if question.process !== null}Process {question.process}.
      {/if}It asks for the {question.kind === "profile"
        ? "credential profile"
        : "secret"}
      <strong>{question.name}</strong> of the open workspace{workspaceName
        ? ` (${workspaceName})`
        : ""}.
    </p>
    <p class="hint">
      Allow it only if you started this program yourself, for example
      <code>enodix-cli</code> or a Nornir script in a terminal. The answer holds for
      this program until the app closes; it never gets another workspace's logins.
    </p>
    <div class="actions">
      <button
        type="button"
        data-agent-question-refuse
        onmousedown={(event) => event.preventDefault()}
        onclick={() => answer(question, false)}>Refuse</button
      >
      <button
        type="button"
        data-agent-question-allow
        onmousedown={(event) => event.preventDefault()}
        onclick={() => answer(question, true)}
        >Allow until the app closes</button
      >
    </div>
  </div>
{/each}

<style>
  .question {
    position: fixed;
    right: 1rem;
    top: 3rem; /* below the top bar */
    z-index: 13;
    width: min(28rem, calc(100% - 2rem));
    display: grid;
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

  .program {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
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
