<script lang="ts">
  // Permissions… on a file or folder of the device (#167): the mode it has
  // now as a grid of read, write and execute boxes and as octal, set with
  // SFTP's setstat. Owner and group are shown, never changed. A production
  // host asks once more before the change is made. It only renders: the
  // device's answer (and its refusal, shown here) is the core's.
  import { onDestroy, onMount, tick } from "svelte";
  import {
    filePermissions,
    setFilePermissions,
    type Permissions,
  } from "./files";
  import { focusUncovered, overTab } from "./overWindow";

  interface Props {
    id: number;
    /** The folder shown on the device, and the entry's name in it. */
    folder: string;
    entry: string;
    /** The host's name. */
    name: string;
    production: boolean;
    /** The change went through: the mode the device holds now. */
    onchanged: (entry: string, permissions: Permissions) => void;
    onclose: () => void;
  }

  let { id, folder, entry, name, production, onchanged, onclose }: Props =
    $props();

  const WHO = ["Owner", "Group", "Others"] as const;
  const WHAT = ["Read", "Write", "Execute"] as const;
  /** The bit of who `row` (0 owner) and what `column` (0 read) is. */
  const bit = (row: number, column: number) =>
    1 << ((2 - row) * 3 + (2 - column));

  let current = $state<Permissions | null>(null);
  /** The mode being set, all twelve bits (setuid, setgid and sticky are
   * kept as they are on the device). */
  let mode = $state(0);
  let typed = $state("");
  let busy = $state(true);
  let saving = $state(false);
  let closed = false;
  onDestroy(() => (closed = true));
  let asking = $state(false);
  let error = $state<string | null>(null);
  let cancelButton = $state<HTMLButtonElement>();
  let octalInput = $state<HTMLInputElement>();

  const octal = (value: number) => value.toString(8).padStart(4, "0");
  /** The typed octal, when it is a mode. */
  const parsed = $derived.by(() => {
    const text = typed.trim();
    if (!/^[0-7]{1,4}$/.test(text)) return null;
    // Up to three digits are the nine bits: setuid, setgid and sticky stay
    // as the device has them. Four digits are the whole mode.
    const value = parseInt(text, 8);
    return text.length < 4 ? ((current?.mode ?? 0) & 0o7000) | value : value;
  });
  const changed = $derived(
    current !== null && parsed !== null && parsed !== current.mode,
  );
  const special = $derived(mode & 0o7000);

  onMount(() => {
    void (async () => {
      try {
        const read = await filePermissions(id, folder, entry);
        current = read;
        mode = read.mode;
        typed = octal(read.mode);
      } catch (reason) {
        error = String(reason);
      } finally {
        busy = false;
      }
      await tick();
      focusUncovered(octalInput);
    })();
  });

  function toggle(row: number, column: number) {
    const next = (parsed ?? mode) ^ bit(row, column);
    mode = next;
    typed = octal(next);
  }

  function typedOctal(value: string) {
    typed = value;
    if (/^[0-7]{1,4}$/.test(value.trim())) mode = parsed ?? mode;
  }

  function apply() {
    if (!changed || parsed === null) return;
    if (production && !asking) {
      asking = true;
      void tick().then(() => cancelButton?.focus());
      return;
    }
    void save(parsed);
  }

  async function save(next: number) {
    saving = true;
    error = null;
    asking = false;
    // The tab may show the dialog of another entry by the time it is done.
    const changed = entry;
    try {
      const now = await setFilePermissions(id, folder, changed, next);
      if (!closed) onclose();
      onchanged(changed, now);
    } catch (reason) {
      error = String(reason);
    } finally {
      saving = false;
    }
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    if (asking) asking = false;
    else onclose();
  }
</script>

<div
  class="backdrop"
  use:overTab
  role="dialog"
  tabindex="-1"
  aria-labelledby="files-permissions-title"
  data-files-permissions
  data-environment={production ? "production" : undefined}
  onkeydown={keydown}
>
  <form
    class="card"
    onsubmit={(event) => {
      event.preventDefault();
      apply();
    }}
  >
    <h3 id="files-permissions-title">Permissions of {entry}</h3>
    {#if busy}
      <p class="muted" data-files-permissions-busy>Asking the device…</p>
    {/if}
    {#if current}
      <p class="muted" data-files-permissions-owner>
        Owner {current.owner ?? "not said"}, group {current.group ?? "not said"} (shown
        here, not changed)
      </p>
      <table class="grid" data-files-permissions-grid>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">Who</span></th>
            {#each WHAT as what (what)}
              <th scope="col">{what}</th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each WHO as who, row (who)}
            <tr>
              <th scope="row">{who}</th>
              {#each WHAT as what, column (what)}
                <td>
                  <input
                    type="checkbox"
                    name="permissions-{who}-{what}"
                    aria-label="{who} {what.toLowerCase()}"
                    data-files-permissions-bit="{who.toLowerCase()}-{what.toLowerCase()}"
                    checked={((parsed ?? mode) & bit(row, column)) !== 0}
                    disabled={saving || asking}
                    onchange={() => toggle(row, column)}
                  />
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
      <label class="octal">
        Octal
        <input
          name="permissions-octal"
          class="mono"
          bind:this={octalInput}
          value={typed}
          maxlength="4"
          size="5"
          autocomplete="off"
          spellcheck="false"
          disabled={saving || asking}
          data-files-permissions-octal
          aria-invalid={parsed === null}
          oninput={(event) => typedOctal(event.currentTarget.value)}
        />
      </label>
      <p class="muted" data-files-permissions-now>
        Now <span class="mono" data-files-permissions-text>{current.text}</span>
        ({current.octal}){special !== 0
          ? `; the setuid, setgid or sticky bits (${octal(special).slice(0, 1)}) stay as they are unless you type all four digits`
          : ""}
      </p>
      {#if parsed === null}
        <p class="error" role="alert" data-files-permissions-invalid>
          A mode is one to four octal digits, 0 to 7777.
        </p>
      {/if}
    {/if}
    {#if error}
      <p class="error" role="alert" data-files-permissions-error>{error}</p>
    {/if}
    {#if asking}
      <p data-files-permissions-production>
        {name} is a production host. Set the mode of {entry} to {typed.trim()}?
      </p>
    {/if}
    <div class="actions">
      <button
        type="button"
        data-files-permissions-action="cancel"
        bind:this={cancelButton}
        onclick={() => (asking ? (asking = false) : onclose())}
        >{asking ? "Back" : "Cancel"}</button
      >
      <button
        type="submit"
        class={production ? "danger" : ""}
        data-files-permissions-action="apply"
        disabled={busy || saving || !changed}>Set permissions</button
      >
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(26rem, 100%);
    max-height: 100%;
    overflow: auto;
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  .card p,
  h3 {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .muted {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .error {
    color: var(--danger);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .grid {
    border-collapse: collapse;
    font-size: var(--text-xs);
  }

  .grid th,
  .grid td {
    padding: var(--space-1) var(--space-2);
    text-align: center;
  }

  .grid th[scope="row"] {
    text-align: left;
  }

  .octal {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  button.danger {
    color: var(--danger);
    border-color: var(--danger);
  }
</style>
