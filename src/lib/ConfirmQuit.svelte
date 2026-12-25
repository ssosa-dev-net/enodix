<script lang="ts">
  // Closing the main window while sessions are live, in it or in session
  // windows (#88), Files tabs' transfers run or wait (#106), or jobs run
  // (#124), or something typed is not saved: asked once, then every window
  // closes.
  import { onMount } from "svelte";
  import { transfersText, unsavedEditsText } from "./fileTransfers.svelte";
  import { overWindow } from "./overWindow";
  import { inSessionWindows } from "./windows";

  interface Props {
    /** The app's name, as the shell gives it. */
    product: string;
    /** How many sessions are connecting or connected, in every window. */
    live: number;
    /** How many of them are in session windows. */
    elsewhere: number;
    /** How many transfers the Files tabs have running or waiting. */
    transfers?: number;
    /** How many jobs run, in every workspace: closing cancels them. */
    jobs?: number;
    /** How many Files tabs hold edited text not saved (#167): closing drops
     * it. */
    edits?: number;
    /** The folders whose description, as typed, is not saved (#650). */
    descriptions?: string[];
    /** The forms with something typed that is not saved. */
    forms?: string[];
    onquit: () => void;
    oncancel: () => void;
  }

  let {
    product,
    live,
    elsewhere,
    transfers = 0,
    jobs = 0,
    edits = 0,
    descriptions = [],
    forms = [],
    onquit,
    oncancel,
  }: Props = $props();

  let cancel: HTMLButtonElement;

  // Taken from the terminal; Enter by reflex keeps everything open.
  onMount(() => cancel.focus());

  const sessions = $derived(live === 1 ? "1 session" : `${live} sessions`);
  const where = $derived(inSessionWindows(live, elsewhere));
  const open = $derived(
    live === 0
      ? ""
      : `${sessions}${where} ${live === 1 ? "is" : "are"} still open`,
  );
  const moving = $derived(
    transfers === 0
      ? ""
      : `${transfersText(transfers)} ${transfers === 1 ? "is" : "are"} running or waiting in Files tabs`,
  );
  const unsaved = $derived(edits === 0 ? "" : unsavedEditsText(edits));
  const typed = $derived(
    [
      descriptions.length === 0
        ? ""
        : `what you typed as the description of ${descriptions.join(" and ")} is not saved`,
      forms.length === 0
        ? ""
        : `${forms.join(" and ")} ${forms.length === 1 ? "is" : "are"} not saved`,
    ]
      .filter(Boolean)
      .join("; "),
  );
  const running = $derived(
    jobs === 0
      ? ""
      : `${jobs === 1 ? "1 job is" : `${jobs} jobs are`} still running`,
  );
  /** What closing cancels. */
  const cancelled = $derived(
    [
      transfers === 0 ? "" : transfers === 1 ? "the transfer" : "the transfers",
      jobs === 0 ? "" : jobs === 1 ? "the job" : "the jobs",
    ]
      .filter(Boolean)
      .join(" and "),
  );
  /** What closing ends. */
  const ends = $derived(
    [
      live === 0 ? "" : live === 1 ? "ends the session" : "ends the sessions",
      cancelled ? `cancels ${cancelled}` : "",
      edits === 0 && !typed ? "" : "drops the unsaved text",
    ]
      .filter(Boolean)
      .join(", "),
  );
  const lost = $derived(
    [open, moving, running, unsaved, typed].filter(Boolean).join("; "),
  );
</script>

<div
  class="backdrop"
  use:overWindow={oncancel}
  role="dialog"
  aria-modal="true"
  aria-labelledby="confirm-quit-title"
  data-confirm-quit
>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      oncancel();
    }}
  >
    <h2 id="confirm-quit-title">Close {product || "the app"}?</h2>
    <p
      data-quit-transfers={transfers || undefined}
      data-quit-jobs={jobs || undefined}
      data-quit-edits={edits || undefined}
    >
      {lost.slice(0, 1).toUpperCase() + lost.slice(1)}. Closing {ends} and closes
      every window.
    </p>
    <div class="actions">
      <button type="submit" data-quit="cancel" bind:this={cancel}>Cancel</button
      >
      <button type="button" data-quit="close" onclick={onquit}>Close all</button
      >
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
  }

  form {
    width: min(26rem, 100%);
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

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
