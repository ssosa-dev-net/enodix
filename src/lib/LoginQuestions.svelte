<script lang="ts" module>
  // What the user ticked on the last passphrase try, by key file: a wrong
  // passphrase asks again, and the boxes stay as they were (#121).
  let carried: { keyFile: string; remember: boolean; save: boolean } | null =
    null;
</script>

<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { LoginPrompt } from "./session";

  interface Props {
    /** The server's questions; a new prompt needs a new component. */
    prompt: LoginPrompt;
    /** False until the answers can be sent. */
    ready: boolean;
    /** Whether the device's login banner is in the terminal behind (#134):
     * the card then sits at the bottom, leaving it readable and scrollable. */
    banner?: boolean;
    onanswer: (answers: string[]) => void;
    oncancel: () => void;
  }

  let { prompt, ready, banner = false, onanswer, oncancel }: Props = $props();

  const ask = untrack(() => prompt.passphrase ?? null);
  // A passphrase question has one field; its second answer is what to keep
  // of it, chosen with the two boxes below it (#121).
  const questions = untrack(() =>
    prompt.passphrase ? prompt.questions.slice(0, 1) : prompt.questions,
  );
  let answers = $state(untrack(() => prompt.questions).map(() => ""));
  // A first try starts clean; a retry of the same key keeps the boxes.
  const kept = untrack(() =>
    ask && ask.attempt > 1 && carried?.keyFile === ask.keyFile ? carried : null,
  );
  let remember = $state(kept?.remember ?? false);
  let save = $state(kept?.save ?? false);
  let form: HTMLFormElement;

  // The terminal has focus; take it, so the user can type at once.
  onMount(() => form.querySelector("input")?.focus());

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (ask) {
      answers[1] = save ? "profile" : remember ? "session" : "";
      carried = { keyFile: ask.keyFile, remember, save };
    }
    onanswer(answers);
  }
</script>

<div class="overlay" class:below-banner={banner}>
  <form
    class="questions"
    data-login-prompt
    data-passphrase-prompt={ask ? "" : undefined}
    bind:this={form}
    onsubmit={submit}
    aria-label="Login questions"
  >
    <h2>{prompt.name || "The server asks"}</h2>
    {#if banner}
      <p class="banner-note" data-login-banner-above>
        The login banner is in the terminal above.
      </p>
    {/if}
    {#if prompt.instructions}
      <p class="instructions">{prompt.instructions}</p>
    {/if}
    {#each questions as question, index (index)}
      <label>
        {question.text.trim()}
        <input
          name={`answer-${index}`}
          type={question.echo ? "text" : "password"}
          bind:value={answers[index]}
          autocomplete="off"
          spellcheck="false"
        />
      </label>
    {/each}
    {#if ask}
      <label class="check">
        <input
          type="checkbox"
          data-passphrase-remember
          checked={remember || save}
          disabled={save}
          onchange={(event) => (remember = event.currentTarget.checked)}
        />
        Remember until the app closes
      </label>
      <label class="check">
        <input type="checkbox" data-passphrase-save bind:checked={save} />
        Save in the profile
      </label>
    {/if}
    <div class="actions">
      <button type="button" onclick={oncancel}>Cancel</button>
      <button type="submit" disabled={!ready}>Send</button>
    </div>
  </form>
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

  /* The banner stays readable above the card, and the terminal behind
     scrolls (#134). */
  .overlay.below-banner {
    align-items: end;
    background: transparent;
    pointer-events: none;
  }

  .overlay.below-banner > * {
    pointer-events: auto;
  }

  .banner-note {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .questions {
    width: min(22rem, 100%);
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
  }

  .instructions {
    margin: 0;
    font-size: var(--text-sm);
    white-space: pre-line;
    overflow-wrap: anywhere;
  }

  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  label.check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
    color: var(--text);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
