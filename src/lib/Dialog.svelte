<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import type { DialogRequest } from "./inventory.svelte";

  interface Props {
    request: DialogRequest;
    onclose: () => void;
    /** It was closed while its edit was under way (#494), which failed: the
     * dialog can no longer say so. */
    onfailedlater?: (error: string) => void;
  }

  let { request, onclose, onfailedlater }: Props = $props();

  // The form's own copy of the values, filled from the request once (a new
  // request mounts a new dialog).
  let values = $state<Record<string, string>>(
    untrack(() =>
      Object.fromEntries(
        request.fields.map((field) => [field.name, field.value]),
      ),
    ),
  );
  let error = $state<string | null>(null);
  let busy = $state(false);

  // On a slow file server an edit takes a while, and the dialog need not
  // stay in front of the window until then. Another one may be open by the
  // time it is done.
  let closed = false;
  onDestroy(() => (closed = true));

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    const failed = await request.onconfirm({ ...values });
    if (closed) {
      if (failed !== null) onfailedlater?.(failed);
      return;
    }
    error = failed;
    busy = false;
    if (error === null) onclose();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") onclose();
  }
</script>

<svelte:window {onkeydown} />

<div
  class="backdrop"
  role="dialog"
  aria-modal="true"
  aria-labelledby="dialog-title"
>
  <form onsubmit={submit}>
    <h2 id="dialog-title">{request.title}</h2>
    {#if request.message}
      <p>{request.message}</p>
    {/if}
    {#if request.list && request.list.length > 0}
      <ul data-dialog-list>
        {#each request.list as entry, index (index)}
          <li>{entry}</li>
        {/each}
      </ul>
    {/if}

    {#each request.fields as field, index (field.name)}
      {#if field.checkbox}
        <label class="tick">
          <input
            type="checkbox"
            name={field.name}
            checked={values[field.name] === "true"}
            onchange={(event) =>
              (values[field.name] = String(event.currentTarget.checked))}
          />
          {field.label}
        </label>
      {:else}
        <label>
          {field.label}
          {#if field.options}
            <select name={field.name} bind:value={values[field.name]}>
              {#each field.options as option (option.value)}
                <option value={option.value}>{option.label}</option>
              {/each}
            </select>
          {:else if field.multiline}
            <textarea
              name={field.name}
              rows="3"
              bind:value={values[field.name]}
              autocomplete="off"
              spellcheck="false"></textarea>
          {:else}
            <!-- svelte-ignore a11y_autofocus -->
            <input
              name={field.name}
              bind:value={values[field.name]}
              autofocus={index === 0}
              autocomplete="off"
              spellcheck="false"
            />
          {/if}
          {#if field.hint}<small>{field.hint}</small>{/if}
        </label>
      {/if}
    {/each}

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}

    <div class="actions">
      <!-- An edit under way is not undone by closing. -->
      <button type="button" onclick={onclose}
        >{busy ? "Close" : "Cancel"}</button
      >
      <!-- svelte-ignore a11y_autofocus -->
      <button
        type="submit"
        class:danger={request.danger}
        disabled={busy}
        autofocus={request.fields.length === 0}>{request.confirm}</button
      >
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 20;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
  }

  form {
    width: min(24rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .error {
    color: var(--danger);
  }

  ul {
    margin: 0;
    padding: var(--space-2) var(--space-3) var(--space-2) var(--space-5);
    max-height: 12rem;
    overflow-y: auto;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--muted);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }

  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .tick {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  small {
    font-size: var(--text-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  textarea {
    resize: vertical;
    font-family: var(--font-mono);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  .actions button[type="submit"] {
    padding: 0 var(--space-4);
  }

  .danger,
  .danger:hover:not(:disabled) {
    color: var(--on-danger);
    background: var(--danger-fill);
    border-color: var(--danger-fill);
  }
</style>
