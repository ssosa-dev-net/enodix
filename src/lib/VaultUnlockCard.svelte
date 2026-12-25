<script lang="ts">
  // The vault is locked (#96) and something needs it: a reconnect with a
  // stored login, or the user's Unlock (the status line, the palette).
  // Asked in the pane for a reconnect, over the window otherwise. The
  // password goes to the core for one call and is not kept here.
  import { onMount, tick } from "svelte";
  import LockKeyhole from "@lucide/svelte/icons/lock-keyhole";
  import { giveToCard } from "./keys";
  import { focusUncovered, overWindow } from "./overWindow";
  import { unlockVault, vaultFailure } from "./vault";

  interface Props {
    /** Why it is asked. */
    reason: string;
    /** Over the whole window rather than the pane. */
    window?: boolean;
    /** The vault is unlocked. */
    onunlocked: () => void;
    /** Not now: it stays locked. */
    oncancel: () => void;
  }

  let { reason, window = false, onunlocked, oncancel }: Props = $props();

  let password = $state("");
  let failure = $state<string | null>(null);
  let busy = $state(false);
  let input: HTMLInputElement | undefined;

  const takeKeys = () => (window ? focusUncovered(input) : giveToCard(input));
  onMount(takeKeys);

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || password === "") return;
    busy = true;
    try {
      await unlockVault(password);
      password = "";
      onunlocked();
    } catch (error) {
      failure = vaultFailure(error).message;
      password = "";
    } finally {
      busy = false;
    }
    // The field, off meanwhile, has lost the keyboard.
    await tick();
    takeKeys();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      oncancel();
    }
  }
</script>

<div class="overlay" class:window use:overWindow={window ? oncancel : null}>
  <div
    class="card"
    role="alertdialog"
    tabindex="-1"
    aria-label="The vault is locked"
    data-vault-unlock-card
    data-app-question
    {onkeydown}
  >
    <form onsubmit={submit}>
      <!-- The app's own question, framed and marked as the passphrase
           card is: no device's question has these (#345). -->
      <p class="app-mark">This app asks</p>
      <h2><LockKeyhole size={16} aria-hidden="true" /> The vault is locked</h2>
      <p data-vault-unlock-reason>{reason}</p>
      <p>The master password stays on this computer.</p>
      <input
        bind:this={input}
        bind:value={password}
        type="password"
        name="vault-unlock-card-password"
        autocomplete="off"
        aria-label="Master password"
        placeholder="Master password"
        disabled={busy}
      />
      {#if failure}
        <p class="failure" role="alert" data-vault-unlock-card-error>
          {failure}
        </p>
      {/if}
      <div class="actions">
        <button type="button" data-vault-unlock-card="cancel" onclick={oncancel}
          >Not now</button
        >
        <button
          type="submit"
          class="primary"
          data-vault-unlock-card="unlock"
          disabled={busy || password === ""}
          >{busy ? "Unlocking…" : "Unlock"}</button
        >
      </div>
    </form>
  </div>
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

  .overlay.window {
    position: fixed;
  }

  .card {
    width: min(26rem, 100%);
    box-sizing: border-box;
    padding: var(--space-4);
    background: var(--dialog);
    border: 2px solid var(--accent);
    border-radius: var(--radius-lg);
  }

  p.app-mark {
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--accent);
  }

  form {
    display: grid;
    gap: var(--space-3);
    margin: 0;
  }

  h2 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }

  p.failure {
    color: var(--danger);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
