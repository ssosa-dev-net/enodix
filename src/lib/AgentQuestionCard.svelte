<script lang="ts">
  // A program outside every job of the app asks for a login or a secret
  // of the open workspace (#95): it gets nothing before the user's yes.
  // The card names the program by the file the system says it runs (never
  // a name the program gives), with invisible and direction-changing
  // characters written out, its process number, the program that started
  // it as the system reports it (information only: a program can name
  // another as its parent, so nothing is decided on it), the workspace and
  // what it asks for. One card per request, the oldest first and one at
  // a time: they would lie over each other. A yes hands the asker a key
  // that answers its later requests (see `access.rs`).
  // Nothing is focused and no key answers it: only a click on one of its
  // buttons. A long path scrolls inside the card; the buttons stay.
  import { onMount } from "svelte";
  import AgentQuestionAsked from "./AgentQuestionAsked.svelte";
  import {
    agentQuestions,
    answerAgentQuestion,
    isMainWindow,
    onAgentQuestion,
    onAgentQuestionClosed,
    type AgentQuestion,
  } from "./credentials";

  let questions = $state<AgentQuestion[]>([]);

  onMount(() => {
    // Asked in the main window only, as the shell sends them there.
    if (!isMainWindow()) return;
    agentQuestions().then(
      (waiting) => {
        const known = new Set(questions.map((each) => each.id));
        questions = [...questions, ...waiting.filter((q) => !known.has(q.id))];
      },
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

{#if questions.length > 0}
  {#key questions[0].id}
    <AgentQuestionAsked
      question={questions[0]}
      count={questions.length}
      onanswer={answer}
    />
  {/key}
{/if}
