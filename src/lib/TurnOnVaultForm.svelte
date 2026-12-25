<script lang="ts">
  // Turning the vault on: the master password typed twice and the warning
  // that it cannot be recovered. Used by the Preferences' Security section
  // and by a profile or secret saved where only the vault can keep it.
  // In a copy with a data folder of its own the keychain may hold logins of
  // the installed app too: they stay there unless asked for (#519).
  import { vaultRequired } from "./policy.svelte";
  import { appName } from "./session";
  import {
    loginCount,
    otherLogins,
    takeInOtherLogins,
    turnOnVault,
    vaultFailure,
    type VaultStatus,
  } from "./vault";

  interface Props {
    /** Whether the system has a keychain whose entries move into it. */
    keychain: boolean;
    /** Called once the vault is on, with the status it now has, and what
     * there is to say of the logins of others that were asked for. */
    onturnedon: (status: VaultStatus, note?: string) => void;
    oncancel: () => void;
  }

  let { keychain, onturnedon, oncancel }: Props = $props();

  let password = $state("");
  let repeated = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let first = $state<HTMLInputElement>();
  /** The logins in the keychain that are not this copy's; "" for none, null
   * when they cannot be told. */
  let others = $state<string | null>("");
  let takeOthers = $state(false);
  let product = $state("app");

  $effect(() => {
    first?.focus();
  });

  $effect(() => {
    if (!keychain) return;
    otherLogins().then(
      (count) => (others = count ? loginCount(count) : ""),
      () => (others = null),
    );
    appName().then(
      (name) => (product = name || product),
      () => {},
    );
  });

  const differ = $derived(repeated !== "" && password !== repeated);
  const ready = $derived(password !== "" && password === repeated);

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !ready) return;
    busy = true;
    error = null;
    try {
      const status = await turnOnVault(password, repeated);
      password = "";
      repeated = "";
      onturnedon(status, others && takeOthers ? await moveOthers() : undefined);
    } catch (failure) {
      error = vaultFailure(failure).message;
    } finally {
      busy = false;
    }
  }

  /** Moves the logins of others into the vault, which is on by now whatever
   * comes of it; what to say of them. */
  async function moveOthers(): Promise<string> {
    try {
      const left = loginCount(await takeInOtherLogins());
      return left === ""
        ? "The vault is on, and holds the other logins of the keychain too."
        : `The vault is on, and holds the other logins of the keychain too, but for ${left} that this copy has under the same name with another value: they are still in the keychain.`;
    } catch (failure) {
      const again = vaultRequired()
        ? "They are still in the keychain."
        : "To try again, turn the vault off and on.";
      return `The vault is on, but moving the other logins went wrong: ${vaultFailure(failure).message}. ${again}`;
    }
  }

  // Escape would close the whole dialog; it cancels this form instead. Not
  // once the vault is being turned on: that cannot be taken back (#509).
  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.stopPropagation();
      if (!busy) oncancel();
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<form onsubmit={submit} {onkeydown} data-vault-form>
  <label>
    Master password
    <input
      bind:this={first}
      bind:value={password}
      type="password"
      name="vault-password"
      autocomplete="new-password"
      disabled={busy}
    />
  </label>
  <label>
    The same password again
    <input
      bind:value={repeated}
      type="password"
      name="vault-repeat"
      autocomplete="new-password"
      disabled={busy}
    />
  </label>
  {#if differ}
    <p class="note" data-vault-differ>The two passwords are not the same.</p>
  {/if}
  <p class="warning" data-vault-warning>
    If you forget the master password, nobody can recover it: the profiles and
    secrets in the vault are lost.
    {#if keychain}
      {others === ""
        ? "Every workspace's profiles and secrets"
        : "This copy's profiles and secrets, of every workspace,"} move out of the
      keychain into the vault.
    {/if}
  </p>
  {#if others}
    <fieldset data-vault-others>
      <legend>
        The keychain also holds {others} that this copy does not use: those of the
        installed {product}, or saved by a copy before it had names of its own
        in the keychain.
      </legend>
      <label class="choice">
        <input
          type="radio"
          name="vault-others"
          value="leave"
          checked={!takeOthers}
          disabled={busy}
          onchange={() => (takeOthers = false)}
        />
        Leave them there
      </label>
      <label class="choice">
        <input
          type="radio"
          name="vault-others"
          value="move"
          checked={takeOthers}
          disabled={busy}
          onchange={() => (takeOthers = true)}
        />
        Move them into this vault too: the installed {product} no longer finds them
      </label>
    </fieldset>
  {/if}
  {#if error}
    <p class="error" role="alert" data-vault-error>{error}</p>
  {/if}
  <div class="actions">
    <button type="button" data-vault="cancel" disabled={busy} onclick={oncancel}
      >Cancel</button
    >
    <button
      type="submit"
      class="primary"
      data-vault="confirm"
      disabled={busy || !ready}
      >{busy ? (keychain ? "Moving…" : "Turning on…") : "Turn on"}</button
    >
  </div>
</form>

<style>
  form {
    display: grid;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }

  label {
    display: grid;
    gap: var(--space-1);
  }

  fieldset {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    border: 0;
  }

  legend {
    padding: 0 0 var(--space-1);
    line-height: 1.5;
  }

  .choice {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
  }

  p {
    margin: 0;
  }

  .warning {
    padding: var(--space-2) var(--space-2);
    border: 1px solid var(--danger);
    border-radius: var(--radius-sm);
  }

  .note {
    color: var(--muted);
    line-height: 1.5;
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
