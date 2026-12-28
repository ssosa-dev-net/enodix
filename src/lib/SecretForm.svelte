<script lang="ts">
  import type { WorkspaceRoot } from "./madeFor";
  import { onDestroy, untrack } from "svelte";
  import { saveSecret } from "./profiles.svelte";

  interface Props {
    /** The workspace the secret is of, by its root: the one open when the
     * form was opened. */
    workspace: WorkspaceRoot;
    /** The secret whose value is replaced; null adds one. */
    replacing: string | null;
    onsaved: () => void;
    oncancel: () => void;
  }

  let { workspace, replacing, onsaved, oncancel }: Props = $props();

  const fixed = untrack(() => replacing);
  let name = $state(fixed ?? "");
  // Kept only until saved: the form goes away then.
  let value = $state("");
  // A new secret is a proxy login only if the user says so (#344).
  let proxyLogin = $state(false);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let closed = false;
  onDestroy(() => (closed = true));

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    error = await saveSecret(
      workspace,
      fixed ?? name,
      value,
      fixed !== null,
      proxyLogin,
    );
    busy = false;
    if (error === null) {
      value = "";
      if (!closed) onsaved();
    }
  }
</script>

<form data-secret-form onsubmit={submit}>
  {#if fixed === null}
    <label>
      Secret name
      <!-- svelte-ignore a11y_autofocus -->
      <input
        name="secret-name"
        bind:value={name}
        required
        autofocus
        autocomplete="off"
        spellcheck="false"
        pattern="[A-Za-z0-9._\-]+"
        title="Letters, digits, -, _ and ."
      />
    </label>
  {/if}
  <label>
    {fixed === null ? "Value" : "New value"}
    <!-- svelte-ignore a11y_autofocus -->
    <input
      name="secret-value"
      type="password"
      bind:value
      required
      autofocus={fixed !== null}
      autocomplete="off"
    />
  </label>
  <p class="note">
    Kept for this workspace on this computer (in its keychain, or in the vault).
    The value is not shown again after saving.
  </p>
  {#if fixed === null}
    <label class="check">
      <input
        type="checkbox"
        name="secret-proxy-login"
        bind:checked={proxyLogin}
      />
      <span>
        A proxy login (username:password)
        <small
          >Only a secret marked so is sent to the proxy a host's settings name.
          Leave it off for tokens and keys kept for scripts.</small
        >
      </span>
    </label>
  {/if}

  {#if error}
    <p class="error" role="alert" data-secret-error>{error}</p>
  {/if}

  <div class="actions">
    <button type="button" data-secret-action="cancel" onclick={oncancel}
      >Cancel</button
    >
    <button type="submit" data-secret-action="save" disabled={busy}>Save</button
    >
  </div>
</form>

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

  .check {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    color: var(--text);
  }

  .check small {
    display: block;
    font-size: var(--text-xs);
    color: var(--muted);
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

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
