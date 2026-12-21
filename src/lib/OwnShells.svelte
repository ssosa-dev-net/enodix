<script lang="ts">
  // The local shells of the user's own in the Preferences view (#210): a
  // program and its arguments, listed beside the computer's shells. The core
  // reads what is typed and refuses what could not be opened.
  import { refreshShells, shellList } from "./localShells.svelte";
  import { removeOwnShell, saveOwnShell } from "./preferences.svelte";
  import { ownShellProblem } from "./session";
  import { visible } from "./visible";

  const own = $derived(
    (shellList.shells ?? []).flatMap((shell) =>
      shell.own ? [{ id: shell.id, name: shell.name, ...shell.own }] : [],
    ),
  );

  /** Why each cannot be opened, by id. Each says so when it has looked, so
   * that one on a network that does not answer holds nothing up. */
  let problems = $state<Record<string, string | null>>({});
  let latest = 0;
  $effect(() => {
    const mine = ++latest;
    for (const { id, name } of own) {
      ownShellProblem(name).then(
        (problem) => {
          if (mine === latest) problems[id] = problem;
        },
        () => {},
      );
    }
  });

  /** What the form holds; null while it is closed. `replacing` is the name
   * of the shell it edits, null for a new one. */
  let form = $state<{
    name: string;
    program: string;
    arguments: string;
    replacing: string | null;
  } | null>(null);
  let refused = $state<string | null>(null);
  let saving = $state(false);

  function open(shell: (typeof own)[number] | null) {
    refused = null;
    form = {
      name: shell?.name ?? "",
      program: shell?.program ?? "",
      arguments: shell?.arguments ?? "",
      replacing: shell?.name ?? null,
    };
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!form || saving) return;
    const { replacing, ...typed } = form;
    saving = true;
    try {
      await saveOwnShell(typed, replacing);
      form = null;
      refused = null;
    } catch (error) {
      refused = String(error);
    } finally {
      saving = false;
    }
    await refreshShells();
  }

  async function remove(name: string) {
    if (form?.replacing === name) form = null;
    await removeOwnShell(name);
    await refreshShells();
  }
</script>

<div class="own" data-own-shells>
  {#each own as shell (shell.id)}
    <div class="shell" data-own-shell={shell.name}>
      <span class="what">
        {shell.name}
        <code>{visible(`${shell.program} ${shell.arguments}`.trim())}</code>
      </span>
      <button type="button" data-own-shell-edit onclick={() => open(shell)}
        >Edit</button
      >
      <button
        type="button"
        data-own-shell-remove
        onclick={() => void remove(shell.name)}>Remove</button
      >
      {#if problems[shell.id]}
        <p class="problem" role="status" data-own-shell-problem>
          Cannot be opened: {visible(problems[shell.id] ?? "")}.
        </p>
      {/if}
    </div>
  {/each}

  {#if form}
    <form onsubmit={save} data-own-shell-form>
      <label for="own-shell-program">Program</label>
      <!-- svelte-ignore a11y_autofocus -->
      <input
        id="own-shell-program"
        name="own-shell-program"
        bind:value={form.program}
        required
        autofocus
        autocomplete="off"
        spellcheck="false"
        placeholder="A full path, or a name on the PATH"
      />
      <label for="own-shell-arguments">Arguments</label>
      <input
        id="own-shell-arguments"
        name="own-shell-arguments"
        bind:value={form.arguments}
        autocomplete="off"
        spellcheck="false"
        placeholder="None"
        aria-describedby="own-shell-hint"
      />
      <label for="own-shell-name">Name</label>
      <input
        id="own-shell-name"
        name="own-shell-name"
        bind:value={form.name}
        autocomplete="off"
        spellcheck="false"
        placeholder="The program's"
      />
      <p class="hint" id="own-shell-hint">
        Spaces separate the arguments; put one that holds a space in quotes, "…"
        or '…'. Everything else goes to the program as you write it: \ stays \,
        and variables such as %PATH% or $HOME are not replaced.
      </p>
      {#if refused}
        <p class="problem" role="alert" data-own-shell-error>
          Not saved: {visible(refused)}.
        </p>
      {/if}
      <span class="buttons">
        <button type="submit" disabled={saving}>Save</button>
        <button type="button" onclick={() => (form = null)}>Cancel</button>
      </span>
    </form>
  {:else}
    <button
      type="button"
      class="add"
      title="A program of your own to open as a local shell. Kept on this computer, never in a workspace."
      data-own-shell-add
      onclick={() => open(null)}>Add your own…</button
    >
  {/if}
</div>

<style>
  .own {
    display: grid;
    gap: var(--space-2);
  }

  .shell {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    align-items: center;
    gap: var(--space-1) var(--space-2);
  }

  .what {
    overflow-wrap: anywhere;
  }

  code {
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  form {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  label {
    color: var(--muted);
    font-weight: var(--weight-medium);
  }

  p {
    grid-column: 1 / -1;
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--danger);
  }

  .buttons {
    grid-column: 1 / -1;
    display: flex;
    gap: var(--space-2);
  }

  .add {
    justify-self: start;
  }
</style>
