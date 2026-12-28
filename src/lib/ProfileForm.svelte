<script lang="ts">
  import type { WorkspaceRoot } from "./madeFor";
  import { onDestroy, untrack } from "svelte";
  import {
    listAgentKeys,
    pickKeyFile,
    type AgentKey,
    type ProfileDraft,
    type ProfileSummary,
  } from "./credentials";
  import { giveToView } from "./keys";
  import { profiles, refreshProfiles, saveProfile } from "./profiles.svelte";
  import { onlyTheVault, vaultRequired } from "./policy.svelte";
  import SecretPlace from "./SecretPlace.svelte";
  import { placeDraft, placeReference } from "./secretManagers";
  import TurnOnVaultForm from "./TurnOnVaultForm.svelte";
  import {
    declineVault,
    vaultOffered,
    vaultStatus,
    type VaultStatus,
  } from "./vault";

  interface Props {
    /** The workspace the profile is of, by its root: the one open when the
     * form was opened. */
    workspace: WorkspaceRoot;
    /** The profile being changed; null creates one. */
    profile: ProfileSummary | null;
    /** A name to create the profile under, which cannot be changed. */
    fixedName?: string;
    confirm: string;
    /** Called with the profile's name once it is saved. */
    onsaved: (name: string) => void;
    /** Called when a key file was picked: typing sends `input` by itself. */
    onpicked?: () => void;
    oncancel: () => void;
  }

  let {
    workspace,
    profile,
    fixedName,
    confirm,
    onsaved,
    onpicked,
    oncancel,
  }: Props = $props();

  let closed = false;
  onDestroy(() => (closed = true));

  // The form's own copy, filled from the profile once.
  const initial = untrack(() => profile);
  let name = $state(untrack(() => fixedName) ?? initial?.name ?? "");
  let username = $state(initial?.username ?? "");
  let kind = $state<"password" | "private_key" | "agent">(
    initial?.auth.kind ?? "password",
  );
  let password = $state("");
  let keyFile = $state(
    initial?.auth.kind === "private_key" ? initial.auth.key_file : "",
  );
  let passphrase = $state("");
  /** The agent's key this profile names (a fingerprint, or what was stored:
   * a comment), "" for any; and whether it is the only one tried (#122). */
  let agentKey = $state(
    initial?.auth.kind === "agent" ? (initial.auth.key ?? "") : "",
  );
  let onlyThisKey = $state(
    initial?.auth.kind === "agent" ? initial.auth.only_this_key : false,
  );
  /** The agent's keys once listed; why they could not be, if so. */
  let agentKeys = $state<AgentKey[] | null>(null);
  let agentKeysError = $state<string | null>(null);
  let removePassphrase = $state(false);
  let enableSecret = $state("");
  let removeEnableSecret = $state(false);
  /** Where the password or passphrase is, and the enable secret (#177). */
  let secretPlace = $state(placeDraft(initial?.managed?.secret));
  let enablePlace = $state(placeDraft(initial?.managed?.enable_secret));
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** Saving where only the vault can keep a profile (no keychain, or a
   * policy that requires the vault, #176) and it is off: why it must be
   * turned on, then the form that does it. */
  let needsVault = $state<"explain" | "turn-on" | null>(null);
  /** Saving the first password of somebody new (#509): where it should be
   * kept, then the form that turns the vault on, then what that had to say
   * of the keychain's other logins. */
  let offer = $state<"ask" | "turn-on" | "note" | null>(null);
  let offerNote = $state("");
  let question = $state<HTMLElement>();

  // Secrets left blank keep what is stored, if anything is: a secret a
  // manager keeps is not stored here.
  const storedHere = !initial?.managed?.secret;
  const hasPassword = initial?.auth.kind === "password" && storedHere;
  const hasPassphrase =
    initial?.auth.kind === "private_key" &&
    initial.auth.has_passphrase &&
    storedHere;
  const hasEnableSecret =
    (initial?.has_enable_secret ?? false) && !initial?.managed?.enable_secret;

  /** A manager keeps the login's secret (an agent has none). */
  const secretElsewhere = $derived(
    kind !== "agent" && secretPlace.manager !== "",
  );
  const enableElsewhere = $derived(enablePlace.manager !== "");

  function auth(): ProfileDraft["auth"] {
    switch (kind) {
      case "password":
        return {
          kind,
          password:
            secretElsewhere || (password === "" && hasPassword)
              ? null
              : password,
        };
      case "private_key":
        return {
          kind,
          key_file: keyFile.trim(),
          passphrase: secretElsewhere
            ? null
            : removePassphrase
              ? ""
              : passphrase === ""
                ? null
                : passphrase,
        };
      case "agent": {
        const key = agentKey.trim();
        return {
          kind,
          key: key === "" ? null : key,
          only_this_key: key !== "" && onlyThisKey,
        };
      }
    }
  }

  async function loadAgentKeys() {
    agentKeys = null;
    agentKeysError = null;
    try {
      const keys = await listAgentKeys();
      // A key stored by its comment is shown as the entry that has it.
      const stored = agentKey.trim();
      const entry = keys.find(
        (key) =>
          key.fingerprint === stored ||
          key.fingerprint === `SHA256:${stored}` ||
          (stored !== "" && key.comment === stored),
      );
      if (entry) agentKey = entry.fingerprint;
      agentKeys = keys;
    } catch (reason) {
      agentKeysError = String(reason);
      agentKeys = [];
    }
  }

  // The keys are asked of the agent when the form first shows the agent.
  let asked = false;
  $effect(() => {
    if (kind === "agent" && !asked) {
      asked = true;
      void loadAgentKeys();
    }
  });

  /** Each key once: a certificate shares its key's fingerprint, so it is
   * not an option of its own, only a note on its key's. */
  const options = $derived.by(() => {
    const byFingerprint = new Map<
      string,
      { key: AgentKey; certificate: boolean }
    >();
    for (const key of agentKeys ?? []) {
      const known = byFingerprint.get(key.fingerprint);
      if (!known) {
        byFingerprint.set(key.fingerprint, {
          key,
          certificate: key.certificate,
        });
      } else if (key.certificate) {
        known.certificate = true;
      } else if (known.key.certificate) {
        byFingerprint.set(key.fingerprint, { key, certificate: true });
      }
    }
    return [...byFingerprint.values()];
  });

  const keyLabel = ({
    key,
    certificate,
  }: {
    key: AgentKey;
    certificate: boolean;
  }) =>
    `${key.comment || "(no comment)"} · ${key.algorithm}${certificate ? " (used with its certificate)" : ""} · ${key.fingerprint}`;

  /** What was stored but the agent does not list. */
  const unlisted = $derived(
    agentKeys !== null &&
      agentKey !== "" &&
      !agentKeys.some((key) => key.fingerprint === agentKey),
  );

  function draft(): ProfileDraft {
    return {
      name,
      username,
      auth: auth(),
      enable_secret: enableElsewhere
        ? null
        : removeEnableSecret
          ? ""
          : enableSecret === ""
            ? null
            : enableSecret,
    };
  }

  const managed = () => ({
    secret: secretElsewhere ? placeReference(secretPlace) : null,
    enable_secret: placeReference(enablePlace),
  });

  async function browse() {
    const file = await pickKeyFile();
    if (file === null) return;
    keyFile = file;
    onpicked?.();
  }

  /** A password, passphrase or enable secret was typed, to be kept here. */
  const typedSecret = $derived(
    (!secretElsewhere &&
      ((kind === "password" && password !== "") ||
        (kind === "private_key" && !removePassphrase && passphrase !== ""))) ||
      (!enableElsewhere && !removeEnableSecret && enableSecret !== ""),
  );

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    if (profiles.view.needs_vault) needsVault = "explain";
    else if (typedSecret && (await offered())) offer = "ask";
    else await save();
  }

  /** Whether to ask where logins should be kept. If that cannot be told,
   * the save goes ahead and says what is wrong. */
  async function offered(): Promise<boolean> {
    busy = true;
    try {
      return (await vaultOffered()) === true;
    } catch {
      return false;
    } finally {
      busy = false;
    }
  }

  // The question itself has the focus, not an answer: the Enter that saved
  // the form must not choose one.
  $effect(() => {
    if (offer === "ask" || offer === "note") question?.focus();
  });

  async function keepInKeychain() {
    if (busy) return;
    busy = true;
    try {
      if ((await vaultStatus()) === "unlocked") {
        // Turned on since the question came up, in another window or by a
        // turn on that went wrong half way: the keychain is not used now.
        offerNote =
          "The vault was turned on meanwhile, so your logins are kept there. Settings can turn it off.";
        offer = "note";
        busy = false;
        return;
      }
      await declineVault();
    } catch {
      // Asked again another time; the profile is saved all the same.
    }
    offer = null;
    await save();
  }

  async function vaultChosen(_status: VaultStatus, note?: string) {
    await refreshProfiles();
    if (note) {
      offerNote = note;
      offer = "note";
    } else await saveIntoVault();
  }

  async function saveIntoVault() {
    offer = null;
    await save();
  }

  async function save() {
    busy = true;
    error = await saveProfile(
      workspace,
      initial?.name ?? null,
      draft(),
      managed(),
    );
    busy = false;
    if (error === null && !closed) onsaved(name.trim());
  }

  // Escape goes back to the form (TurnOnVaultForm's own Escape goes back
  // to the explanation) rather than closing the dialog and what was typed.
  function onkeydown(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    if (needsVault === "explain" || offer === "ask" || offer === "note") {
      event.stopPropagation();
      if (busy) return;
      needsVault = null;
      offer = null;
    }
  }

  /** The vault is on: the profile typed is saved into it. */
  async function vaultTurnedOn(status: VaultStatus, note?: string) {
    needsVault = null;
    await vaultChosen(status, note);
  }

  /** There is a keychain, which the policy keeps from being used. */
  const keychainBarred = $derived(profiles.view.no_keychain === null);

  const keep = (stored: boolean) => (stored ? "Unchanged" : "");
</script>

{#if needsVault}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="needs-vault" data-needs-vault={needsVault} {onkeydown}>
    <p>
      {keychainBarred
        ? `${onlyTheVault() ?? "The vault is needed"}, so profiles can only be kept there, behind a master password.`
        : "This system has no keychain the app can use, so profiles can only be kept in the vault, behind a master password."}
      {keychainBarred && !vaultRequired()
        ? "Try again in a moment, or turn the vault on to save this profile now"
        : "Turn the vault on to save this profile"}; what you typed is kept
      meanwhile.
    </p>
    {#if needsVault === "turn-on"}
      <TurnOnVaultForm
        keychain={keychainBarred}
        onturnedon={vaultTurnedOn}
        oncancel={() => (needsVault = "explain")}
      />
    {:else}
      <div class="actions">
        <button
          type="button"
          data-needs-vault-action="back"
          onclick={() => (needsVault = null)}>Back</button
        >
        <button
          type="button"
          class="primary"
          {@attach giveToView}
          data-needs-vault-action="turn-on"
          onclick={() => (needsVault = "turn-on")}>Turn on the vault…</button
        >
      </div>
    {/if}
  </div>
{:else if offer}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="needs-vault" data-vault-offer={offer} {onkeydown}>
    {#if offer === "turn-on"}
      <TurnOnVaultForm
        keychain
        onturnedon={vaultChosen}
        oncancel={() => (offer = "ask")}
      />
    {:else if offer === "note"}
      <p bind:this={question} tabindex="-1" role="status">{offerNote}</p>
      <div class="actions">
        <button
          type="button"
          class="primary"
          data-vault-offer-action="save"
          disabled={busy}
          onclick={saveIntoVault}>{confirm}</button
        >
      </div>
    {:else}
      <p bind:this={question} tabindex="-1">
        Where should your logins be kept? This is asked once; Settings can
        change it later. What you typed is kept meanwhile.
      </p>
      <div class="place">
        <button
          type="button"
          data-vault-offer-action="keychain"
          aria-describedby="offer-keychain"
          disabled={busy}
          onclick={keepInKeychain}>This computer's keychain</button
        >
        <p class="note" id="offer-keychain">
          Nothing to type at the start. Programs that run as you can read it.
        </p>
      </div>
      <div class="place">
        <button
          type="button"
          data-vault-offer-action="vault"
          aria-describedby="offer-vault"
          disabled={busy}
          onclick={() => (offer = "turn-on")}>The vault…</button
        >
        <p class="note" id="offer-vault">
          One encrypted file. You type a master password when the app starts and
          after it locks.
        </p>
      </div>
      <div class="actions">
        <button
          type="button"
          data-vault-offer-action="back"
          disabled={busy}
          onclick={() => (offer = null)}>Back</button
        >
      </div>
    {/if}
  </div>
{:else}
  <form class="profile" onsubmit={submit}>
    {#if fixedName === undefined}
      <label>
        Profile name
        <input
          name="profile-name"
          bind:value={name}
          required
          {@attach giveToView}
          autocomplete="off"
          spellcheck="false"
        />
      </label>
    {/if}
    <label>
      Username
      <input
        name="profile-username"
        bind:value={username}
        required
        {@attach (field) => {
          if (fixedName !== undefined) giveToView(field);
        }}
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label>
      Log in with
      <select name="profile-auth" bind:value={kind}>
        <option value="password">Password</option>
        <option value="private_key">Private key</option>
        <option value="agent">SSH agent</option>
      </select>
    </label>
    {#if kind === "password"}
      <SecretPlace
        label="Password"
        name="profile-secret"
        bind:place={secretPlace}
      >
        <label>
          Password
          <input
            name="profile-password"
            type="password"
            bind:value={password}
            required={!hasPassword}
            placeholder={keep(hasPassword)}
            autocomplete="off"
          />
        </label>
      </SecretPlace>
    {:else if kind === "agent"}
      <p class="note" data-agent-note>
        Uses the keys of the SSH agent running on this computer: the one
        SSH_AUTH_SOCK names, else on Windows the OpenSSH agent or Pageant. The
        private keys never leave it. Without a key picked, each is tried in the
        agent's order.
      </p>
      <label>
        Key
        <select
          name="profile-agent-key"
          data-agent-key
          bind:value={agentKey}
          disabled={agentKeys === null}
        >
          <option value="">Any key the agent holds</option>
          {#if unlisted}
            <option value={agentKey}>{agentKey} (not in the agent now)</option>
          {/if}
          {#each options as option (option.key.fingerprint)}
            <option value={option.key.fingerprint}>{keyLabel(option)}</option>
          {/each}
        </select>
      </label>
      {#if agentKeysError}
        <p class="note" data-agent-keys-error>
          The agent's keys could not be listed: {agentKeysError}
        </p>
      {:else if agentKeys !== null && agentKeys.length === 0}
        <p class="note" data-agent-keys-empty>
          The agent holds no keys (add one with ssh-add).
        </p>
      {/if}
      <label class="check">
        <input
          type="checkbox"
          name="profile-agent-only"
          bind:checked={onlyThisKey}
          disabled={agentKey === ""}
        />
        Only this key: try no other, so a device that allows few tries is never used
        up
      </label>
      <p class="note">
        The key is tried first (its certificates, if the agent holds any, before
        it). A failed login says how many keys were tried.
      </p>
    {:else}
      <label>
        Private key file
        <span class="row">
          <input
            name="profile-key-file"
            bind:value={keyFile}
            required
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" onclick={browse}>Browse…</button>
        </span>
      </label>
      <SecretPlace
        label="Passphrase"
        name="profile-secret"
        bind:place={secretPlace}
      >
        <label>
          Passphrase (if the key has one)
          <input
            name="profile-passphrase"
            type="password"
            bind:value={passphrase}
            placeholder={keep(hasPassphrase)}
            disabled={removePassphrase}
            autocomplete="off"
          />
        </label>
        {#if hasPassphrase}
          <label class="check">
            <input type="checkbox" bind:checked={removePassphrase} />
            The key has no passphrase any more
          </label>
        {/if}
      </SecretPlace>
    {/if}
    <SecretPlace
      label="Enable secret"
      name="profile-enable-secret"
      bind:place={enablePlace}
    >
      <label>
        Enable secret (optional)
        <input
          name="profile-enable"
          type="password"
          bind:value={enableSecret}
          placeholder={keep(hasEnableSecret)}
          disabled={removeEnableSecret}
          autocomplete="off"
        />
      </label>
      {#if hasEnableSecret}
        <label class="check">
          <input type="checkbox" bind:checked={removeEnableSecret} />
          Remove the enable secret
        </label>
      {/if}
    </SecretPlace>

    <p class="note">
      Secrets are kept on this computer (in its keychain, or in the vault when
      it is on), never in the workspace. One kept in a secret manager is not
      copied here: only where it is.
    </p>

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}

    <div class="actions">
      <button type="button" onclick={oncancel}>Cancel</button>
      <button type="submit" disabled={busy}>{confirm}</button>
    </div>
  </form>
{/if}

<style>
  form {
    display: grid;
    gap: var(--space-3);
  }

  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  label.check {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-top: calc(-1 * var(--space-1-5));
  }

  .row {
    display: flex;
    gap: var(--space-1-5);
  }

  .row input {
    flex: 1;
  }

  .note {
    margin: 0;
    font-size: var(--text-xs);
    line-height: 1.5;
    color: var(--muted);
  }

  .error {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .needs-vault {
    display: grid;
    gap: var(--space-3);
    font-size: var(--text-sm);
  }

  .needs-vault p {
    margin: 0;
    line-height: 1.5;
  }

  .needs-vault p:focus {
    outline: none;
  }

  .place {
    display: grid;
    justify-items: start;
    gap: var(--space-1);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
