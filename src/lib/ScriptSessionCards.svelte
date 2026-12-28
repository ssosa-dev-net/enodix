<script lang="ts">
  // Scripts that drive open sessions (#161), in the main window's bottom
  // notices: the questions they put (a grant, a send the paste's checks
  // ask about), and while any run holds sessions, which ones, each with
  // Take back. A grant
  // also ends with its run, when the session closes or reconnects, or when
  // the user types into the session; the list follows the core's
  // (`script-sessions-changed`).
  import { onMount } from "svelte";
  import { isMainWindow } from "./credentials";
  import ScriptSessionQuestion from "./ScriptSessionQuestion.svelte";
  import {
    answerScriptQuestion,
    onScriptGrantsChanged,
    onScriptQuestion,
    onScriptQuestionClosed,
    revokeScriptGrant,
    scriptGrants,
    scriptQuestions,
    type RunGrants,
    type ScriptQuestion,
  } from "./scriptSessions";
  import { visibleName } from "./visible";

  let questions = $state<ScriptQuestion[]>([]);
  let grants = $state<RunGrants[]>([]);

  /** The runs still holding a session, with only those sessions. */
  const holding = $derived(
    grants
      .map((run) => ({
        ...run,
        sessions: run.sessions.filter((session) => session.ended === null),
      }))
      .filter((run) => run.sessions.length > 0),
  );

  function reload() {
    scriptGrants().then(
      (now) => (grants = now),
      () => {},
    );
  }

  onMount(() => {
    // Asked in the main window only, as the shell sends them there.
    if (!isMainWindow()) return;
    scriptQuestions().then(
      (waiting) => {
        const known = new Set(questions.map((each) => each.id));
        questions = [...questions, ...waiting.filter((q) => !known.has(q.id))];
      },
      () => {},
    );
    reload();
    const stop = onScriptQuestion((question) => {
      if (questions.some((each) => each.id === question.id)) return;
      questions = [...questions, question];
    });
    const stopClosed = onScriptQuestionClosed((id) => {
      questions = questions.filter((each) => each.id !== id);
    });
    const stopChanged = onScriptGrantsChanged(reload);
    return () => {
      void stop.then((unlisten) => unlisten());
      void stopClosed.then((unlisten) => unlisten());
      void stopChanged.then((unlisten) => unlisten());
    };
  });

  async function answer(
    question: ScriptQuestion,
    allow: boolean,
    sessions: number[],
  ) {
    questions = questions.filter((each) => each.id !== question.id);
    try {
      await answerScriptQuestion(question.id, allow, sessions);
    } catch {
      // Answered already, or the app is closing: nothing to do.
    }
    reload();
  }

  async function revoke(run: number, session: number | null) {
    try {
      await revokeScriptGrant(run, session);
    } catch {
      // Ended already: the list catches up below.
    }
    reload();
  }
</script>

{#if questions.length > 0 || holding.length > 0}
  <div class="cards" data-script-sessions>
    {#each questions as question (question.id)}
      <ScriptSessionQuestion {question} onanswer={answer} />
    {/each}
    {#each holding as run (run.run)}
      <div class="grant" role="status" data-script-grant={run.run}>
        <p class="title">
          The script job <strong>{visibleName(run.job)}</strong> drives
        </p>
        <ul>
          {#each run.sessions as session (session.session)}
            <li data-script-grant-session={session.session}>
              <span class="name">{visibleName(session.name)}</span>
              {#if session.environment === "production"}
                <span class="badge">production</span>
              {/if}
              <button
                type="button"
                data-script-grant-revoke={session.session}
                onclick={() => revoke(run.run, session.session)}
                >Take back</button
              >
            </li>
          {/each}
        </ul>
        {#if run.sessions.length > 1}
          <div class="actions">
            <button
              type="button"
              data-script-grant-revoke-all
              onclick={() => revoke(run.run, null)}>Take back all</button
            >
          </div>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .cards {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
    display: grid;
    gap: var(--space-2);
  }

  .grant {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-2) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-small);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: var(--space-0-5);
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  .name {
    flex: 1 1 auto;
    min-width: 0;
    overflow-wrap: anywhere;
    font-weight: var(--weight-semibold);
  }

  .badge {
    color: var(--env-production-text);
    font-size: var(--text-xs);
  }

  button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
  }
</style>
