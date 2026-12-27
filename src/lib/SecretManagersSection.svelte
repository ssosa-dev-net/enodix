<script lang="ts">
  // The Preferences view's Secret managers section (#177): the command line
  // client that reads a profile's secret from each manager, with its full
  // path, and the one to run instead of the one on the PATH.
  import { onMount } from "svelte";
  import { changePreferences, preferences } from "./preferences.svelte";
  import {
    pickManagerProgram,
    secretManagerPrograms,
    type ManagerProgram,
  } from "./secretManagers";
  import { visible } from "./visible";

  let programs = $state<ManagerProgram[]>([]);
  let error = $state<string | null>(null);

  async function refresh() {
    try {
      const listed = await secretManagerPrograms();
      programs = Array.isArray(listed) ? listed : [];
      error = null;
    } catch (reason) {
      error = String(reason);
    }
  }

  onMount(() => void refresh());

  /** Runs the program at `path` for `manager`; empty: the PATH's. */
  async function choose(manager: string, path: string) {
    const { [manager]: _gone, ...rest } =
      preferences.current.secretManagerPrograms ?? {};
    await changePreferences({
      secretManagerPrograms: path === "" ? rest : { ...rest, [manager]: path },
    });
    await refresh();
  }

  async function browse(program: ManagerProgram) {
    const picked = await pickManagerProgram(program.title);
    if (picked) await choose(program.manager, picked);
  }
</script>

<section class="managers" data-setting data-secret-managers>
  <h4>Secret managers</h4>
  <p class="hint">
    A credential profile can name an item of your team's secret manager in place
    of a password. The manager's own command line client then reads it when a
    login needs it. Sign in to the client yourself, as its makers describe.
  </p>
  <ul>
    {#each programs as program (program.manager)}
      <li data-secret-manager={program.manager}>
        <label for={`secret-manager-${program.manager}`}>{program.title}</label>
        <span
          class="path"
          data-secret-manager-state={program.path !== null
            ? "found"
            : program.chosen
              ? "problem"
              : "missing"}
        >
          {#if program.path !== null}
            <code>{visible(program.path)}</code>
            {program.chosen ? "(chosen here)" : "(from the PATH)"}
          {:else}
            {visible(program.problem ?? "")}
          {/if}
        </span>
        <span class="own">
          <input
            id={`secret-manager-${program.manager}`}
            name={`secret-manager-${program.manager}`}
            type="text"
            value={preferences.current.secretManagerPrograms?.[
              program.manager
            ] ?? ""}
            placeholder={`The ${program.program} on the PATH`}
            title="The full path of the program to run instead"
            autocomplete="off"
            spellcheck="false"
            onchange={(event) =>
              void choose(program.manager, event.currentTarget.value.trim())}
          />
          <button
            type="button"
            data-secret-manager-action="browse"
            onclick={() => void browse(program)}>Browse…</button
          >
          {#if program.chosen}
            <button
              type="button"
              data-secret-manager-action="reset"
              onclick={() => void choose(program.manager, "")}
              >Use the one on the PATH</button
            >
          {/if}
        </span>
      </li>
    {/each}
  </ul>
  <div class="buttons">
    <button
      type="button"
      data-secret-manager-action="check"
      onclick={() => void refresh()}>Check again</button
    >
  </div>
  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}
</section>

<style>
  .managers {
    display: grid;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }

  h4 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  p,
  ul {
    margin: 0;
    padding: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  ul {
    display: grid;
    gap: var(--space-2);
    list-style: none;
  }

  li {
    display: grid;
    gap: var(--space-1);
  }

  label {
    font-weight: var(--weight-medium);
  }

  .own {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
  }

  .own input {
    flex: 1;
    min-width: 12rem;
  }

  .hint,
  .path {
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  /* What the core says goes on after a name; here it stands alone. */
  .path {
    display: block;
  }

  .path:not([data-secret-manager-state="found"])::first-letter {
    text-transform: uppercase;
  }

  .path[data-secret-manager-state="problem"],
  .error {
    color: var(--danger);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
  }
</style>
