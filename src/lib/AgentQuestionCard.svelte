<script lang="ts">
  // A program outside every job of the app asks for a login or a secret
  // of the open workspace (#95): it gets nothing before the user's yes.
  // The card names the program by the file the system says it runs (never
  // a name the program gives), with invisible and direction-changing
  // characters written out, its process number, the program that started
  // it as the system reports it (information only: a program can name
  // another as its parent, so nothing is decided on it), the workspace and
  // what it asks for. One card per request. A yes hands the asker a key
  // that answers its later requests (see `access.rs`).
  // Nothing is focused and no key answers it: only a click on one of its
  // buttons. A long path scrolls inside the card; the buttons stay.
  import { onMount } from "svelte";
  import {
    agentQuestions,
    answerAgentQuestion,
    isMainWindow,
    onAgentQuestion,
    onAgentQuestionClosed,
    type AgentQuestion,
  } from "./credentials";
  import { inventory } from "./inventory.svelte";
  import { visible } from "./visible";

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
    // A question whose time passed is gone from the core: off the screen.
    const stopClosed = onAgentQuestionClosed((id) => {
      questions = questions.filter((each) => each.id !== id);
    });
    return () => {
      void stop.then((unlisten) => unlisten());
      void stopClosed.then((unlisten) => unlisten());
    };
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
            <span class="pid">{` (process ${question.callerProcess})`}</span
            >{/if}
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
        <code>enodix-cli</code> run by hand asks each time. The key holds in
        this workspace until you take it back (Credentials), the app closes, or
        8 hours pass. Allow it only if you started it yourself, for example
        <code>enodix-cli</code> or a Nornir script in a terminal. It never gets another
        workspace's logins.
      </p>
    </div>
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
        onclick={() => answer(question, true)}>Allow</button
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
