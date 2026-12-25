<script lang="ts">
  // The Preferences view's Security section: whether credentials are in
  // the keychain or the vault; turning the vault on, changing its master
  // password and turning it off. Without a keychain (Linux) the vault is
  // the only store: it has to be on to keep anything, and cannot be turned
  // off. A policy (#176) can require it too, and say when it locks at the
  // latest: that part is shown as it holds, with a note.
  import { refreshProfiles } from "./profiles.svelte";
  import {
    heldNumber,
    heldOr,
    heldPreference,
    vaultRequired,
  } from "./policy.svelte";
  import { changePreferences, preferences } from "./preferences.svelte";
  import TurnOnVaultForm from "./TurnOnVaultForm.svelte";
  import { followUndecided, refreshUndecided } from "./undecided.svelte";
  import UndecidedLogins from "./UndecidedLogins.svelte";
  import {
    changeVaultPassword,
    computerWatchStatus,
    forgetMissingVault,
    onComputerWatchChanged,
    onVaultChanged,
    turnOffVault,
    vaultFailure,
    vaultKeychain,
    vaultStatus,
    type ComputerWatch,
    type VaultStatus,
  } from "./vault";

  /** The longest idle lock there is. */
  const LONGEST_IDLE_MINUTES = 1440;

  /** The minutes offered for the idle lock where the computer locking is
   * not heard. */
  const OFFERED_IDLE_MINUTES = 15;

  /** The form shown: turning on, changing the password, turning off. */
  type Mode = "on" | "change" | "off";

  let status = $state<VaultStatus | null>(null);
  let missingError = $state("");

  /** The vault turned off while its file is missing (#98). */
  async function forgetMissing() {
    try {
      status = await forgetMissingVault();
      missingError = "";
      void refreshProfiles();
    } catch (error) {
      missingError = vaultFailure(error).message;
    }
  }
  /** Whether the system has a keychain (assumed until known). */
  let keychain = $state(true);
  let mode = $state<Mode | null>(null);
  let current = $state("");
  let password = $state("");
  let repeated = $state("");
  let error = $state<string | null>(null);
  /** What was just done, said once. */
  let done = $state<string | null>(null);
  let busy = $state(false);
  let first = $state<HTMLInputElement>();

  vaultStatus().then(
    (value) => (status = value),
    (failure) => (error = String(failure)),
  );
  // Locked or unlocked from the status line, the palette or the idle lock.
  $effect(() => {
    const stop = onVaultChanged((value) => (status = value));
    return () => void stop.then((unlisten) => unlisten());
  });
  $effect(followUndecided);
  vaultKeychain().then(
    (value) => (keychain = value),
    (failure) => (error = String(failure)),
  );

  /** What the app watches of the computer (#355): never assumed. */
  let watch = $state<ComputerWatch | null>(null);
  /** A change came: newer than the first answer, which then counts not. */
  let changed = false;
  computerWatchStatus().then(
    (value) => {
      if (!changed) watch = value ?? null;
    },
    () => {},
  );
  $effect(() => {
    const stop = onComputerWatchChanged((value) => {
      changed = true;
      watch = value;
    });
    return () => void stop.then((unlisten) => unlisten());
  });
  /** What the policy says of the two locks, and what holds with it. */
  const heldMinutes = $derived(heldPreference("vaultLockMinutes"));
  const heldComputer = $derived(heldPreference("vaultLockWithComputer"));
  const idleMinutes = $derived(
    heldNumber("vaultLockMinutes", preferences.current.vaultLockMinutes),
  );
  const locksWithComputer = $derived(
    heldOr(heldComputer, preferences.current.vaultLockWithComputer),
  );
  /** The option is on, but the computer locking is not heard. */
  const notWatched = $derived(
    locksWithComputer && watch !== null && !watch.locking,
  );

  /** Keeps the minutes typed; what cannot be used is put back. */
  function chooseMinutes(field: HTMLInputElement) {
    const minutes = Number(field.value);
    const most = heldMinutes?.atMost;
    const usable =
      field.value !== "" &&
      Number.isInteger(minutes) &&
      minutes >= (heldMinutes ? 1 : 0) &&
      (most === undefined || minutes <= most);
    if (usable)
      void changePreferences({
        vaultLockMinutes: Math.min(minutes, LONGEST_IDLE_MINUTES),
      });
    field.value = String(idleMinutes);
  }

  function turnedOn(next: VaultStatus, note?: string) {
    status = next;
    cancel();
    done = note ?? null;
    void refreshProfiles();
  }

  $effect(() => {
    if (mode) first?.focus();
  });

  const differ = $derived(repeated !== "" && password !== repeated);
  const newPasswordReady = $derived(password !== "" && password === repeated);

  function open(next: Mode) {
    cancel();
    done = null;
    mode = next;
  }

  function cancel() {
    mode = null;
    current = "";
    password = "";
    repeated = "";
    error = null;
  }

  /** Runs `action` for the open form; `message` is said once it worked. */
  async function run(
    event: SubmitEvent,
    ready: boolean,
    action: () => Promise<VaultStatus | void>,
    message: string | null,
  ) {
    event.preventDefault();
    if (busy || !ready) return;
    busy = true;
    error = null;
    try {
      const next = await action();
      if (next) status = next;
      cancel();
      done = message;
      void refreshProfiles();
    } catch (failure) {
      const reason = vaultFailure(failure);
      error =
        reason.kind === "wrongPassword"
          ? "That is not the master password."
          : reason.message;
      // Refused perhaps as there are logins to choose, found only now.
      void refreshUndecided();
    } finally {
      busy = false;
    }
  }

  // Escape closes the whole dialog; keep it from doing so mid-form.
  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && mode) {
      event.stopPropagation();
      cancel();
    }
  }
</script>

<section
  class="security"
  data-vault-status={status}
  data-vault-keychain={keychain}
>
  <h3>Security</h3>
  {#if status === "off" && !keychain}
    <p data-vault-no-keychain>
      This system has no keychain the app can use, so credential profiles and
      secrets can only be kept in the vault: an encrypted file behind a master
      password asked for once at every start. Turn it on to store any.
    </p>
  {:else if status === "off" && vaultRequired()}
    <p data-held="vault">
      Your organisation requires the vault: an encrypted file behind a master
      password asked for once at every start. Until you turn it on, the
      credential profiles and secrets in the system's keychain are not used, and
      none can be saved. Turning it on moves them into it.
    </p>
  {:else if status === "off"}
    <p>
      Credential profiles and secrets are kept in the system's keychain. A vault
      keeps them in an encrypted file instead, behind a master password asked
      for once at every start.
    </p>
  {/if}
  {#if status === "missing"}
    <p data-vault-missing>
      The vault was on, but its file is gone: saved logins are neither read nor
      saved until it is back. Put the file back and start the app again, or turn
      the vault off
      {vaultRequired()
        ? "and on again to begin a new one, without the logins that were in it."
        : "to keep logins in the system's keychain from now on."}
    </p>
    {#if missingError}<p class="error" data-vault-error>{missingError}</p>{/if}
    <div>
      <button type="button" data-vault="forget-missing" onclick={forgetMissing}
        >Turn the vault off</button
      >
    </div>
  {/if}
  {#if status === "off"}
    {#if !mode}
      <div>
        <button type="button" data-vault="turn-on" onclick={() => open("on")}
          >Turn on the vault…</button
        >
      </div>
    {/if}
  {:else if status === "unlocked" || status === "locked"}
    <p>
      Credential profiles and secrets of every workspace are kept in the vault,
      behind the master password.
    </p>
    <div class="idle">
      <label for="vault-lock-minutes">Lock the vault after</label>
      <input
        id="vault-lock-minutes"
        name="vault-lock-minutes"
        type="number"
        min={heldMinutes ? 1 : 0}
        max={heldMinutes?.atMost ?? LONGEST_IDLE_MINUTES}
        step="1"
        value={idleMinutes}
        aria-describedby={heldMinutes ? "held-vault-lock-minutes" : undefined}
        onchange={(event) => chooseMinutes(event.currentTarget)}
      />
      <span>minutes without input{heldMinutes ? "" : " (0: never)"}</span>
    </div>
    {#if heldMinutes}
      <p
        class="held"
        id="held-vault-lock-minutes"
        data-held={heldMinutes.setting}
      >
        {heldMinutes.note}
      </p>
    {/if}
    <label class="check">
      <input
        type="checkbox"
        name="vault-lock-with-computer"
        checked={locksWithComputer}
        disabled={heldComputer !== null}
        aria-describedby={heldComputer
          ? "held-vault-lock-with-computer"
          : undefined}
        onchange={(event) =>
          void changePreferences({
            vaultLockWithComputer: event.currentTarget.checked,
          })}
      />
      Lock when the computer locks or sleeps
    </label>
    {#if heldComputer}
      <p
        class="held"
        id="held-vault-lock-with-computer"
        data-held={heldComputer.setting}
      >
        {heldComputer.note}
      </p>
    {/if}
    {#if notWatched && watch}
      <p
        class="warning"
        role="status"
        data-computer-watch={watch.sleeping ? "sleep-only" : "none"}
      >
        {watch.sleeping
          ? "Only sleep is heard here, not the computer locking"
          : "The computer locking and sleeping are not heard here"}{watch.problem
          ? ` (${watch.problem})`
          : ""}.
        {#if idleMinutes === 0}
          Lock after some minutes without input instead:
          <button
            type="button"
            data-computer-watch-idle
            onclick={() =>
              void changePreferences({
                vaultLockMinutes: OFFERED_IDLE_MINUTES,
              })}>Lock after {OFFERED_IDLE_MINUTES} minutes</button
          >
        {:else}
          The vault still locks after {idleMinutes}
          {idleMinutes === 1 ? "minute" : "minutes"} without input.
        {/if}
      </p>
    {/if}
    <p>
      Locking wipes the master key and the stored logins from memory; open
      sessions stay connected, and a reconnect that needs a stored login asks
      for the master password first. The status line's Lock locks it now.
    </p>
    <UndecidedLogins />
    {#if !mode && status === "unlocked"}
      <div class="buttons">
        <button type="button" data-vault="change" onclick={() => open("change")}
          >Change the master password…</button
        >
        {#if !vaultRequired()}
          <button
            type="button"
            data-vault="turn-off"
            onclick={() => open("off")}>Turn off the vault…</button
          >
        {/if}
      </div>
    {/if}
    {#if vaultRequired()}
      <p class="held" data-held="vault">
        Your organisation requires the vault, so it stays on
      </p>
    {/if}
  {/if}

  {#if done}
    <p class="note" role="status" data-vault-done>{done}</p>
  {/if}

  {#if mode === "on"}
    <TurnOnVaultForm {keychain} onturnedon={turnedOn} oncancel={cancel} />
  {:else if mode === "change"}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <form
      onsubmit={(event) =>
        run(
          event,
          current !== "" && newPasswordReady,
          () => changeVaultPassword(current, password, repeated),
          "The master password was changed. The old one no longer opens the vault.",
        )}
      {onkeydown}
      data-vault-change-form
    >
      <label>
        Current master password
        <input
          bind:this={first}
          bind:value={current}
          type="password"
          name="vault-current"
          autocomplete="current-password"
          disabled={busy}
        />
      </label>
      <label>
        New master password
        <input
          bind:value={password}
          type="password"
          name="vault-new"
          autocomplete="new-password"
          disabled={busy}
        />
      </label>
      <label>
        The new password again
        <input
          bind:value={repeated}
          type="password"
          name="vault-new-repeat"
          autocomplete="new-password"
          disabled={busy}
        />
      </label>
      {#if differ}
        <p class="note" data-vault-differ>
          The two new passwords are not the same.
        </p>
      {/if}
      <p class="warning" data-vault-warning>
        If you forget the new master password, nobody can recover it.
      </p>
      <div class="actions">
        <button type="button" data-vault="cancel" onclick={cancel}
          >Cancel</button
        >
        <button
          type="submit"
          class="primary"
          data-vault="change-confirm"
          disabled={busy || current === "" || !newPasswordReady}
          >{busy ? "Changing…" : "Change"}</button
        >
      </div>
    </form>
  {:else if mode === "off" && !keychain}
    <div class="explained" data-vault-off-no-keychain>
      <p>
        The vault cannot be turned off here: this system has no keychain the app
        can use, so there is no other store to move the profiles and secrets to.
        They stay in the vault.
      </p>
      <div class="actions">
        <button type="button" data-vault="cancel" onclick={cancel}>Close</button
        >
      </div>
    </div>
  {:else if mode === "off"}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <form
      onsubmit={(event) =>
        run(
          event,
          current !== "",
          () => turnOffVault(current),
          "The vault is off: profiles and secrets are back in the system's keychain.",
        )}
      {onkeydown}
      data-vault-off-form
    >
      <p>
        Every workspace's profiles and secrets move back into the system's
        keychain, and the vault file is deleted. No master password is asked for
        at start any more.
      </p>
      <label>
        Master password
        <input
          bind:this={first}
          bind:value={current}
          type="password"
          name="vault-off-password"
          autocomplete="current-password"
          disabled={busy}
        />
      </label>
      <div class="actions">
        <button type="button" data-vault="cancel" onclick={cancel}
          >Cancel</button
        >
        <button
          type="submit"
          class="primary"
          data-vault="turn-off-confirm"
          disabled={busy || current === ""}
          >{busy ? "Moving…" : "Turn off"}</button
        >
      </div>
    </form>
  {/if}

  {#if error}
    <p class="error" role="alert" data-vault-error>{error}</p>
  {/if}
</section>

<style>
  .security {
    display: grid;
    gap: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  .idle {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .idle input {
    width: 5rem;
  }

  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  p {
    margin: 0;
    line-height: 1.5;
  }

  form {
    display: grid;
    gap: var(--space-2);
  }

  label {
    display: grid;
    gap: var(--space-1);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .explained {
    display: grid;
    gap: var(--space-2);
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

  .held {
    color: var(--muted);
    font-size: var(--text-xs);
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
