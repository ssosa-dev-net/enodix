<script lang="ts">
  // The question over a pane (#151): the log file's name has a `{ticket}`
  // (a change or incident number, say), and it is asked as the session
  // opens. Pane-scoped like the other questions about one session. Empty
  // or Skip goes on with no ticket; Escape does the same.
  import { onMount } from "svelte";
  import { focusUncovered } from "./overWindow";

  interface Props {
    /** The ticket typed, or null to go on without one. */
    onanswer: (ticket: string | null) => void;
  }

  let { onanswer }: Props = $props();

  let ticket = $state("");
  let field = $state<HTMLInputElement>();

  onMount(() => focusUncovered(field));

  function submit(event: SubmitEvent) {
    event.preventDefault();
    const typed = ticket.trim();
    onanswer(typed === "" ? null : typed);
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    onanswer(null);
  }
</script>

<div class="overlay">
  <div
    class="card"
    role="dialog"
    aria-label="Ticket for the session log"
    tabindex="-1"
    data-log-ticket
    onkeydown={keydown}
  >
    <form onsubmit={submit}>
      <h2>Ticket for the session log</h2>
      <p>
        The log file's name has a ticket in it (a change or incident number, for
        example). It is only used to name the file.
      </p>
      <input
        bind:this={field}
        bind:value={ticket}
        type="text"
        name="log-ticket"
        autocomplete="off"
        spellcheck="false"
        placeholder="CHG12345"
        aria-label="Ticket"
        data-log-ticket-input
      />
      <div class="actions">
        <button
          type="button"
          data-log-ticket-skip
          onclick={() => onanswer(null)}>No ticket</button
        >
        <button type="submit" data-log-ticket-open>Open</button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    position: absolute;
    inset: 0;
    z-index: 2;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
    overflow: auto;
  }

  form {
    display: grid;
    gap: var(--space-3);
  }

  .card {
    width: min(26rem, 100%);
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

  p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
