<script lang="ts" module>
  // What the user ticked on the last passphrase try, by key file: a wrong
  // passphrase asks again, and the boxes stay as they were (#121).
  let carried: { keyFile: string; remember: boolean; save: boolean } | null =
    null;
</script>

<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { giveToCard } from "./keys";
  import type { AskingDevice, LoginPrompt } from "./session";

  interface Props {
    /** The server's questions; a new prompt needs a new component. */
    prompt: LoginPrompt;
    /** False until the answers can be sent. */
    ready: boolean;
    /** Whether the device's login banner is in the terminal behind (#134):
     * the card then sits at the bottom, leaving it readable and scrollable. */
    banner?: boolean;
    /** What the first fields hold already (a username typed before). */
    filled?: string[];
    onanswer: (answers: string[]) => void;
    oncancel: () => void;
  }

  let {
    prompt,
    ready,
    banner = false,
    filled = [],
    onanswer,
    oncancel,
  }: Props = $props();

  // Whose questions these are (#345). Only the app's own say so with a
  // `device` of null; anything else is a server's, whose words are shown
  // quoted under a line the app writes, never as the card's title.
  const device = untrack(() =>
    prompt.device === null
      ? null
      : (prompt.device ?? { host: "", jumpHost: null }),
  );
  /** A server as the card names it, from what the app knows of it. */
  const named = (server: AskingDevice) =>
    server.jumpHost
      ? `The jump host ${server.jumpHost}${server.host ? ` (${server.host})` : ""}`
      : server.host || "The server";
  const asker = device ? named(device) : null;
  // Where the answers go: the server, for its own questions and for the
  // login the app asks for it; nowhere for a key's passphrase.
  const sentTo = untrack(
    () => device ?? (prompt.passphrase ? null : (prompt.sentTo ?? null)),
  );
  // Named on the Send button too, beside the fields, so the host is in
  // view wherever the card has been scrolled to.
  const sendLabel = sentTo
    ? `Send to ${sentTo.jumpHost || sentTo.host || "the server"}`
    : "Send";
  const ask = untrack(() => (device ? null : (prompt.passphrase ?? null)));
  // A passphrase question has one field; its second answer is what to keep
  // of it, chosen with the two boxes below it (#121).
  const questions = untrack(() =>
    ask ? prompt.questions.slice(0, 1) : prompt.questions,
  );
  let answers = $state(
    untrack(() => prompt.questions.map((_, index) => filled[index] ?? "")),
  );
  // A first try starts clean; a retry of the same key keeps the boxes.
  const kept = untrack(() =>
    ask && ask.attempt > 1 && carried?.keyFile === ask.keyFile ? carried : null,
  );
  let remember = $state(kept?.remember ?? false);
  let save = $state(kept?.save ?? false);
  let form: HTMLFormElement;

  // The terminal has focus; take it, so the user can type at once. The
  // card is not scrolled to the field: its top, which names who asks,
  // stays in view (#345).
  onMount(() => {
    const inputs = [...form.querySelectorAll("input")];
    const first = inputs.find((_, index) => !answers[index]) ?? inputs[0];
    giveToCard(first, { preventScroll: true });
    if (form.parentElement) form.parentElement.scrollTop = 0;
  });

  /** Coming back to the tab, the field that was left has the keyboard, not
   * the first one: a password would show in that of a username. */
  function onfocusin({ target }: FocusEvent) {
    if (!(target instanceof HTMLInputElement) || target.type === "checkbox")
      return;
    delete form.querySelector<HTMLElement>("[data-card-keys]")?.dataset
      .cardKeys;
    target.dataset.cardKeys = "";
  }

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
    class:from-app={!device}
    data-passphrase-prompt={ask ? "" : undefined}
    data-app-question={device ? undefined : ""}
    data-device-question={device ? "" : undefined}
    bind:this={form}
    onsubmit={submit}
    {onfocusin}
    aria-label={device ? `Login questions from ${asker}` : "Login questions"}
  >
    {#if device}
      <h2 data-login-asker>{asker} asks; your answer is sent to it.</h2>
    {:else}
      <p class="app-mark">This app asks</p>
      <h2>{prompt.name || (ask ? "Key passphrase" : "Log in")}</h2>
      {#if sentTo}
        <p class="banner-note" data-login-sent-to>
          Your answer is sent to {named(sentTo)}.
        </p>
      {/if}
    {/if}
    {#if banner}
      <p class="banner-note" data-login-banner-above>
        The login banner is in the terminal above.
      </p>
    {/if}
    {#if device}
      {#if prompt.name.trim() || prompt.instructions.trim()}
        <blockquote class="device-words" data-device-words>
          {#if prompt.name.trim()}
            <p class="device-name">{prompt.name.trim()}</p>
          {/if}
          {#if prompt.instructions.trim()}
            <p class="instructions">{prompt.instructions.trim()}</p>
          {/if}
        </blockquote>
      {/if}
    {:else if prompt.instructions}
      <p class="instructions">{prompt.instructions}</p>
    {/if}
    {#if ask}
      <p class="banner-note">
        It opens the key on this computer and is never sent to the device.
      </p>
    {/if}
    {#each questions as question, index (index)}
      <label>
        {#if device}
          <!-- The server's words, quoted as its instructions are. -->
          <span class="device-words device-label" data-device-label
            >{question.text.trim()}</span
          >
        {:else}
          {question.text.trim()}
        {/if}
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
      <button type="submit" disabled={!ready} data-login-send
        >{sendLabel}</button
      >
    </div>
  </form>
</div>

<style>
  /* The card is centred by its margins, which give way when it is taller
     than the pane: its top, naming who asks, can always be scrolled to. */
  .overlay {
    position: absolute;
    inset: 0;
    display: grid;
    padding: var(--space-6);
    background: var(--backdrop);
    overflow: auto;
  }

  /* The banner stays readable above the card, and the terminal behind
     scrolls (#134). */
  .overlay.below-banner {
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
    margin: auto;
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
    overflow-wrap: anywhere;
  }

  .overlay.below-banner .questions {
    margin: auto auto 0;
  }

  /* A server's card keeps the line naming it in view as it scrolls. */
  h2[data-login-asker] {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--dialog);
  }

  /* The app's own questions (#345): a frame and a mark no server's words
     can reach, which a server's card never has. */
  .questions.from-app {
    border: 2px solid var(--accent);
  }

  .app-mark {
    margin: 0;
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--accent);
  }

  /* A server's own words, quoted under the line the app writes. */
  .device-words {
    margin: 0;
    display: grid;
    gap: var(--space-1);
    padding: var(--space-2) var(--space-3);
    border-left: 3px solid var(--border-strong);
    background: var(--surface);
    border-radius: var(--radius-sm);
    /* Marks that draw past the text stay inside the quote. */
    overflow: hidden;
  }

  .device-label {
    font-size: var(--text-xs);
    color: var(--text);
    overflow-wrap: anywhere;
  }

  .device-name {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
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
