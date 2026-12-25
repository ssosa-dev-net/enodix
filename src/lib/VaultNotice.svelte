<script lang="ts">
  // What the vault's record found (#98): its file gone while the vault is
  // on, or the file in use older than the one last saved on this computer;
  // and the logins it has with other values than the keychain (#520). And
  // that the policy requires a vault that is off (#176).
  // A card in the corner that never takes focus and never blocks the
  // window: the app goes on, and saved logins wait for the answer.
  import { onMount } from "svelte";
  import { vaultRequired } from "./policy.svelte";
  import { followUndecided, undecided } from "./undecided.svelte";
  import UndecidedLogins from "./UndecidedLogins.svelte";
  import { openView } from "./views";
  import {
    acceptVaultFile,
    forgetMissingVault,
    onVaultChanged,
    vaultFailure,
    vaultOlderFile,
    vaultStatus,
    type OlderVaultFile,
  } from "./vault";

  let {
    onlocked,
  }: {
    /** The file is back: the vault is locked and asks for its password. */
    onlocked: () => void;
  } = $props();

  let missing = $state(false);
  let off = $state(false);
  /** Turning on the vault that is required is put off, until the next start. */
  let notNow = $state(false);
  let older = $state<OlderVaultFile | null>(null);
  let message = $state("");
  /** The logins to choose are put off, until the next unlock. */
  let later = $state(false);
  const toDecide = $derived(
    undecided.withheld !== null || undecided.logins.length > 0,
  );

  $effect(followUndecided);

  onMount(() => {
    vaultStatus().then(
      (status) => {
        missing = status === "missing";
        off = status === "off";
        if (status === "unlocked") compare();
      },
      () => {},
    );
    // Each unlock is a moment to compare the file.
    const stop = onVaultChanged((status) => {
      older = null;
      message = "";
      later = false;
      missing = status === "missing";
      off = status === "off";
      if (status === "unlocked") compare();
    });
    return () => void stop.then((unlisten) => unlisten());
  });

  function compare() {
    vaultOlderFile().then(
      (found) => (older = found),
      () => {},
    );
  }

  async function lookAgain() {
    const status = await vaultStatus().catch(() => "missing" as const);
    if (status === "missing") {
      message = "The vault file is still missing.";
      return;
    }
    missing = false;
    off = status === "off";
    message = "";
    if (status === "locked") onlocked();
  }

  async function turnOff() {
    try {
      await forgetMissingVault();
      missing = false;
      off = true;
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
      again, or turn the vault off
      {vaultRequired()
        ? "and on again to begin a new one, without the logins that were in it."
        : "to save logins in the keychain from now on."}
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
{:else if off && vaultRequired() && !notNow}
  <aside class="notice" aria-live="polite" data-vault-notice="required">
    <p class="title">Turn on the vault to use saved logins</p>
    <p class="detail">
      Your organisation requires the vault, and it is off. Until you turn it on,
      saved logins are not used and none can be saved: a host asks for its login
      instead. Turning it on moves the logins saved on this computer into it,
      behind a master password you choose.
    </p>
    <div class="actions">
      <button
        type="button"
        data-vault-notice="not-now"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (notNow = true)}>Not now</button
      >
      <button
        type="button"
        data-vault-notice="open"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => openView("preferences")}>Turn on in Preferences…</button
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
{:else if (toDecide || undecided.error) && !later}
  <aside class="notice" aria-live="polite" data-vault-notice="undecided">
    <p class="title">
      {undecided.withheld !== null
        ? "The vault's logins are not used yet"
        : toDecide
          ? "Choose which logins to keep"
          : "Your choice could not be finished"}
    </p>
    <UndecidedLogins onlater={() => (later = true)} />
    {#if !toDecide}
      <div class="actions">
        <button
          type="button"
          data-vault-notice="close"
          onmousedown={(event) => event.preventDefault()}
          onclick={() => (later = true)}>Close</button
        >
      </div>
    {/if}
  </aside>
{/if}

<style>
  .notice {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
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
