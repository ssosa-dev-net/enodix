<script lang="ts">
  // The logins that the vault and the system's keychain both have with
  // different values (#520), after a vault file that came back (a restored
  // backup, a synced folder): which of the two is right only the user can
  // tell, so none is chosen here beforehand. Or, with a keychain that cannot
  // be read, that none of the vault's is used until it is known. Nothing is
  // shown while there is neither. In the card after an unlock and in the
  // Preferences' Security section, which follow them (`followUndecided`).
  import {
    keepChosen,
    refreshUndecided,
    undecided,
    useTheVaults,
  } from "./undecided.svelte";
  import type { KeptLogin, UndecidedLogin } from "./vault";
  import { visible } from "./visible";

  interface Props {
    /** Puts the choice off; without it, it is not offered. */
    onlater?: () => void;
  }

  let { onlater }: Props = $props();

  const logins = $derived(undecided.logins);
  /** What is chosen so far, by `key`. */
  let chosen = $state<Record<string, KeptLogin>>({});
  let busy = $state(false);

  const key = (login: UndecidedLogin) =>
    `${login.kind}\n${login.scope}\n${login.name.toLowerCase()}`;
  // Of those still there: another window may have chosen meanwhile.
  const choices = $derived(
    logins.flatMap((login) => {
      const keep = chosen[key(login)];
      const { scope, name, kind } = login;
      return keep ? [{ scope, name, kind, keep }] : [];
    }),
  );

  function chooseAll(keep: KeptLogin) {
    chosen = Object.fromEntries(logins.map((login) => [key(login), keep]));
  }

  async function keep() {
    if (busy || choices.length === 0) return;
    busy = true;
    await keepChosen(choices);
    chosen = {};
    busy = false;
  }

  async function run(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    await action();
    busy = false;
  }
</script>

{#snippet later()}
  {#if onlater}
    <button
      type="button"
      data-undecided="later"
      title="It is in Preferences, Security until you choose"
      onmousedown={(event) => event.preventDefault()}
      onclick={onlater}>Later</button
    >
  {/if}
{/snippet}

{#snippet choice(login: UndecidedLogin, keep: KeptLogin, label: string)}
  {@const username =
    keep === "vault" ? login.vaultUsername : login.keychainUsername}
  <label class="choice">
    <input
      type="radio"
      name={`undecided ${key(login)}`}
      value={keep}
      checked={chosen[key(login)] === keep}
      disabled={busy}
      onchange={() => (chosen = { ...chosen, [key(login)]: keep })}
    />
    <span
      >{label}{#if username !== null}, user <code>{visible(username)}</code
        >{/if}</span
    >
  </label>
{/snippet}

{#if undecided.withheld !== null}
  <div class="undecided" data-undecided-withheld>
    <p>
      The vault's file came back to this computer or is new here (a restored
      backup, a synced folder), so the system's keychain may have newer logins,
      and it cannot be read: {undecided.withheld}. None of the vault's logins is
      used until the two are compared, or until you choose to use them as they
      are. Nothing is deleted.
    </p>
    <div class="actions">
      {@render later()}
      <button
        type="button"
        data-undecided="use-vault"
        disabled={busy}
        onclick={() => run(useTheVaults)}>Use the vault's</button
      >
      <button
        type="button"
        class="primary"
        data-undecided="look-again"
        disabled={busy}
        onclick={() => run(() => refreshUndecided(true))}
        >{busy ? "Looking…" : "Look again"}</button
      >
    </div>
  </div>
{:else if logins.length > 0}
  <div class="undecided" data-undecided-logins={logins.length}>
    <p>
      The vault and the system's keychain have different values for {logins.length ===
      1
        ? "this login"
        : `these ${logins.length} logins`}, which happens when an older vault
      file comes back (a restored backup, a synced folder). Only you can tell
      which is right, so {logins.length === 1 ? "it is" : "they are"} not used until
      you choose. The one you keep stays in the vault, and the other is deleted.
    </p>
    <ul>
      {#each logins as login (key(login))}
        <li data-undecided-login={login.name} data-undecided-kind={login.kind}>
          <fieldset>
            <legend>
              <span class="name">{visible(login.name)}</span>
              <span class="where"
                >{login.kind === "secret" ? "secret" : "profile"} of {login.workspace ===
                null
                  ? "a workspace not known here"
                  : visible(login.workspace)}, differs in {login.differs.join(
                  ", ",
                )}</span
              >
            </legend>
            {@render choice(login, "vault", "The vault's")}
            {@render choice(login, "keychain", "The keychain's")}
          </fieldset>
        </li>
      {/each}
    </ul>
    {#if logins.length > 1}
      <div class="actions">
        <button
          type="button"
          data-undecided="all-vault"
          disabled={busy}
          onclick={() => chooseAll("vault")}>All from the vault</button
        >
        <button
          type="button"
          data-undecided="all-keychain"
          disabled={busy}
          onclick={() => chooseAll("keychain")}>All from the keychain</button
        >
      </div>
    {/if}
    <div class="actions">
      {@render later()}
      <button
        type="button"
        class="primary"
        data-undecided="keep"
        disabled={busy || choices.length === 0}
        onclick={keep}>{busy ? "Keeping…" : "Keep the chosen"}</button
      >
    </div>
  </div>
{/if}
<!-- Said also once nothing is left to choose. -->
{#if undecided.error}
  <p class="error" role="alert" data-undecided-error>{undecided.error}</p>
{/if}

<style>
  .undecided {
    display: grid;
    gap: var(--space-2);
  }

  p {
    margin: 0;
    line-height: 1.5;
  }

  ul {
    display: grid;
    gap: var(--space-2);
    max-height: calc(var(--space-6) * 10);
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  fieldset {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-4);
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  legend {
    padding: 0;
    overflow-wrap: anywhere;
  }

  .name {
    font-weight: var(--weight-semibold);
  }

  .where {
    color: var(--muted);
  }

  .choice {
    display: flex;
    align-items: baseline;
    gap: var(--space-1-5);
    overflow-wrap: anywhere;
  }

  code {
    font-family: var(--font-mono);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
