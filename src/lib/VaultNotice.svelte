<script lang="ts">
  // What the vault's record found (#98): its file gone while the vault is
  // on, or the file in use older than the one last saved on this computer.
  // A card in the corner that never takes focus and never blocks the
  // window: the app goes on, and saved logins wait for the answer.
  import { onMount } from "svelte";
  import {
    acceptVaultFile,
    forgetMissingVault,
    vaultFailure,
    vaultOlderFile,
    vaultStatus,
    type OlderVaultFile,
  } from "./vault";

  let {
    unlocks,
    onlocked,
  }: {
    /** Counts the vault's unlocks: each is a moment to compare its file. */
    unlocks: number;
    /** The file is back: the vault is locked and asks for its password. */
    onlocked: () => void;
  } = $props();

  let missing = $state(false);
  let older = $state<OlderVaultFile | null>(null);
  let message = $state("");

  onMount(() => {
    vaultStatus().then(
      (status) => (missing = status === "missing"),
      () => {},
    );
  });

  $effect(() => {
    if (unlocks > 0) {
      vaultOlderFile().then(
        (found) => (older = found),
        () => {},
      );
    }
  });

  async function lookAgain() {
    const status = await vaultStatus().catch(() => "missing" as const);
    if (status === "missing") {
      message = "The vault file is still missing.";
      return;
    }
    missing = false;
    message = "";
    if (status === "locked") onlocked();
  }

  async function turnOff() {
    try {
      await forgetMissingVault();
      missing = false;
      message = "";
    } catch (error) {
      message = vaultFailure(error).message;
    }
  }

  async function accept() {
    try {
      await acceptVaultFile();
      older = null;
      message = "";
    } catch (error) {
      message = vaultFailure(error).message;
    }
  }
</script>

{#if missing}
  <aside class="notice" aria-live="polite" data-vault-notice="missing">
    <p class="title">The vault file is missing</p>
    <p class="detail">
      The vault was on, but its file is gone. Saved logins are not read from or
      saved to the system's keychain in its place. Put the file back and look
      again, or turn the vault off to save logins in the keychain from now on.
      Everything else works as before.
    </p>
    {#if message}<p class="detail" data-vault-notice-message>{message}</p>{/if}
    <div class="actions">
      <button
        type="button"
        data-vault-notice="look-again"
        onmousedown={(event) => event.preventDefault()}
        onclick={lookAgain}>Look again</button
      >
      <button
        type="button"
        data-vault-notice="turn-off"
        onmousedown={(event) => event.preventDefault()}
        onclick={turnOff}>Turn the vault off</button
      >
    </div>
  </aside>
{:else if older}
  <aside class="notice" aria-live="polite" data-vault-notice="older">
    <p class="title">This vault file is older</p>
    <p class="detail">
      It is older than the one last saved on this computer (a backup put back,
      or a copy that has not caught up): changes saved here since are not in it.
      Check the profiles and secrets you changed lately. If it is the file you
      want, use it as it is; saving a change to it does the same.
    </p>
    {#if message}<p class="detail" data-vault-notice-message>{message}</p>{/if}
    <div class="actions">
      <button
        type="button"
        data-vault-notice="dismiss"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (older = null)}>Not now</button
      >
      <button
        type="button"
        data-vault-notice="accept"
        onmousedown={(event) => event.preventDefault()}
        onclick={accept}>Use this file as it is</button
      >
    </div>
  </aside>
{/if}

<style>
  .notice {
    position: fixed;
    /* Bottom centre, above the status line: the data card is at the top
       right, the restore bar (#219) at the bottom right. */
    left: 50%;
    transform: translateX(-50%);
    bottom: 2.5rem;
    /* Above the restore bar's cards (#219, z-index 20), which a narrow
       window brings under it: this card is the one to answer first. */
    z-index: 25;
    width: min(26rem, calc(100% - 2rem));
    max-height: calc(100% - 6rem);
    overflow: auto;
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-3) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--warning);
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

  .detail {
    color: var(--muted);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
