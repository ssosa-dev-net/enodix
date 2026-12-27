<script lang="ts">
  // One question from a script job that drives sessions (#161). A grant:
  // the run asks to drive open sessions, and the user ticks which (none is
  // ticked for them: a yes names its sessions). A send: what the script
  // would type, shown whole, as the paste's question would ask it (a
  // production host, a guarded command, the user's paste preferences).
  // Like every question card it takes no answer for a moment after it
  // appears (#350), nothing in it is focused, and only a click answers.
  import { cardHold } from "./cardHold.svelte";
  import GuardedLines from "./GuardedLines.svelte";
  import {
    askedText,
    runStartedText,
    type ScriptQuestion,
  } from "./scriptSessions";
  import { visible } from "./visible";

  interface Props {
    /** The question; a new question needs a new component (`{#key}`). */
    question: ScriptQuestion;
    /** The answer: for a grant, the sessions chosen. */
    onanswer: (
      question: ScriptQuestion,
      allow: boolean,
      sessions: number[],
    ) => void;
  }

  let { question, onanswer }: Props = $props();
  const hold = cardHold();

  let chosen = $state<number[]>([]);

  function toggle(session: number, on: boolean) {
    chosen = on
      ? [...chosen.filter((each) => each !== session), session]
      : chosen.filter((each) => each !== session);
  }

  const guarded = $derived(
    question.kind === "send"
      ? question.guarded.map((hit) => ({ ...hit, sessions: [] }))
      : [],
  );
</script>

<div
  class="question"
  class:production={question.kind === "send" &&
    question.environment === "production"}
  role="alertdialog"
  aria-labelledby={`script-question-${question.id}`}
  data-script-question={question.kind}
  data-script-question-id={question.id}
  data-card-held={hold.held || undefined}
  {@attach hold.guard}
>
  {#if question.kind === "grant"}
    <p class="title" id={`script-question-${question.id}`}>
      A script asks to drive open sessions
    </p>
    <div class="body">
      <p data-script-question-job>
        The script job <strong>{visible(question.job)}</strong>
        <span class="muted"
          >(<span data-script-question-run>{runStartedText(question)}</span
          >)</span
        >
        asks for {askedText(question.asked.map(visible))}. Tick those it may
        type into and read, for this run only.
      </p>
      <ul class="sessions">
        {#each question.sessions as offered (offered.session)}
          <li>
            <label data-script-offered={offered.session}>
              <input
                type="checkbox"
                checked={chosen.includes(offered.session)}
                onchange={(event) =>
                  toggle(offered.session, event.currentTarget.checked)}
              />
              <span class="name">{visible(offered.name)}</span>
              {#if offered.title && offered.title !== offered.name}
                <span class="muted">{visible(offered.title)}</span>
              {/if}
              {#if offered.environment === "production"}
                <span class="badge" data-script-offered-production
                  >production</span
                >
              {/if}
            </label>
            {#if offered.inGroup}
              <p class="muted" data-script-offered-in-group>
                In the multi-send group: the script cannot type there while it
                is.
              </p>
            {/if}
          </li>
        {/each}
      </ul>
      <p class="hint" data-script-question-covers>
        What it types goes through the paste's checks: the command guard, and on
        production you see each text first. Typing in a session takes it back.
        The grant ends with the run, when the session closes, or when you take
        it back.
      </p>
    </div>
    <div class="actions">
      <button
        type="button"
        data-script-question-refuse
        disabled={hold.held}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => onanswer(question, false, [])}>Refuse</button
      >
      <button
        type="button"
        data-script-question-allow
        disabled={hold.held || chosen.length === 0}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => onanswer(question, true, chosen)}
        >Let it drive {chosen.length === 1
          ? "1 session"
          : `${chosen.length} sessions`}</button
      >
    </div>
  {:else}
    <p class="title" id={`script-question-${question.id}`}>
      A script would type into {visible(
        question.name,
      )}{#if question.environment === "production"}, a production host{/if}
    </p>
    <div class="body">
      <p data-script-question-job>
        The script job <strong>{visible(question.job)}</strong>
        <span class="muted"
          >(<span data-script-question-run>{runStartedText(question)}</span
          >)</span
        >
        sends {question.lines === 1
          ? "this line"
          : `these ${question.lines} lines`}:
      </p>
      <pre data-script-question-text>{visible(question.shown)}</pre>
      {#if question.continued}
        <p class="muted" data-script-question-continued>
          Its start was typed on the device's line already, without its Enter:
          this send ends or adds to it.
        </p>
      {/if}
      {#if guarded.length > 0}
        <GuardedLines lines={guarded} />
      {/if}
    </div>
    <div class="actions">
      <button
        type="button"
        data-script-question-refuse
        disabled={hold.held}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => onanswer(question, false, [])}>Cancel</button
      >
      <button
        type="button"
        data-script-question-allow
        disabled={hold.held}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => onanswer(question, true, [])}>Send</button
      >
    </div>
  {/if}
</div>

<style>
  .question {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    gap: var(--space-1-5);
    max-height: 100%;
    padding: var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  .question.production {
    border-left-color: var(--env-production);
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

  .sessions {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: var(--space-0-5);
  }

  label {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-1);
  }

  .name {
    font-weight: var(--weight-semibold);
  }

  .badge {
    color: var(--env-production-text);
    font-size: var(--text-xs);
  }

  .muted,
  .hint {
    color: var(--muted);
  }

  pre {
    margin: 0;
    padding: var(--space-1);
    max-height: 12rem;
    overflow: auto;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
