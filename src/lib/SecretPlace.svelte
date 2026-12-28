<script lang="ts">
  // Where a secret of a credential profile is (#177): on this computer (the
  // form then asks for it, `children`) or in the team's secret manager, by
  // reference. With a manager chosen it shows which client will run, or
  // why none would.
  import { type Snippet } from "svelte";
  import {
    MANAGERS,
    secretManagerPrograms,
    type ManagerProgram,
    type PlaceDraft,
  } from "./secretManagers";
  import { visible } from "./visible";

  interface Props {
    /** What is kept there, to name the choice: "Password". */
    label: string;
    /** The fields' names start with it (`profile-secret`). */
    name: string;
    place: PlaceDraft;
    /** The field for a secret kept on this computer. */
    children: Snippet;
  }

  let { label, name, place = $bindable(), children }: Props = $props();

  let programs = $state<ManagerProgram[]>([]);
  let asked = false;
  $effect(() => {
    if (place.manager === "" || asked) return;
    asked = true;
    secretManagerPrograms().then(
      (listed) => (programs = Array.isArray(listed) ? listed : []),
      () => {},
    );
  });
  const program = $derived(
    programs.find((each) => each.manager === place.manager),
  );
</script>

<label>
  {label} kept in
  <select name={`${name}-manager`} bind:value={place.manager}>
    <option value="">This computer</option>
    {#each MANAGERS as { manager, title } (manager)}
      <option value={manager}>{title}</option>
    {/each}
  </select>
</label>
{#if place.manager === ""}
  {@render children()}
{:else}
  {#if place.manager === "one_password"}
    <label>
      Secret reference
      <input
        name={`${name}-reference`}
        bind:value={place.reference}
        required
        placeholder="op://vault/item/field"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label>
      Account (if you use more than one)
      <input
        name={`${name}-account`}
        bind:value={place.account}
        placeholder="team.1password.com"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
  {:else if place.manager === "bitwarden"}
    <label>
      Item (its id, or its whole name if only one item has it)
      <input
        name={`${name}-item`}
        bind:value={place.item}
        required
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label>
      Field (password, notes or a custom field's name)
      <input
        name={`${name}-field`}
        bind:value={place.itemField}
        required
        autocomplete="off"
        spellcheck="false"
      />
    </label>
  {:else if place.manager === "vault"}
    <label>
      Path, with its mount
      <input
        name={`${name}-path`}
        bind:value={place.path}
        required
        placeholder="secret/network/core"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label>
      Field
      <input
        name={`${name}-field`}
        bind:value={place.pathField}
        required
        autocomplete="off"
        spellcheck="false"
      />
    </label>
  {:else if place.manager === "pass"}
    <label>
      Entry (its first line is the secret)
      <input
        name={`${name}-entry`}
        bind:value={place.entry}
        required
        placeholder="network/core"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
  {/if}
  {#if program}
    <p
      class="note"
      class:problem={program.path === null}
      data-secret-client={program.path === null ? "problem" : "found"}
    >
      {#if program.path !== null}
        Read when a login needs it by <code>{visible(program.path)}</code>, and
        kept nowhere.
      {:else}
        {visible(program.problem ?? "")}
      {/if}
    </p>
  {/if}
{/if}

<style>
  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .note {
    margin: 0;
    font-size: var(--text-xs);
    line-height: 1.5;
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .problem {
    color: var(--danger);
  }
</style>
