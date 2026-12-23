<script lang="ts">
  // Search across every host's latest configuration (#163): "where is this
  // access list?". Literal text by default, a regular expression when
  // asked; case is ignored unless asked. Each hit shows its host, line
  // number and line with a few lines around it; invisible and bidi
  // characters are written out (`visible`). A host opens its history.
  import { searchConfigs, type ConfigSearchResults } from "./jobs";
  import { inventory, workspaceHere } from "./inventory.svelte";
  import { findHost } from "./workspace";
  import { visible } from "./visible";

  interface Props {
    /** Opens a host's history (not offered in a window of its own). */
    onopen?: (host: string) => void;
  }

  let { onopen }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  let query = $state("");
  let regex = $state(false);
  let caseSensitive = $state(false);
  let results = $state<ConfigSearchResults | null>(null);
  /** What `results` were found for. */
  let searched = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);

  function hostName(id: string): string {
    return (
      (inventory.workspace && findHost(inventory.workspace.tree, id)?.name) ||
      id
    );
  }

  async function run() {
    if (busy || !query) return;
    busy = true;
    error = null;
    try {
      results = await searchConfigs(workspace, { query, regex, caseSensitive });
      searched = query;
    } catch (reason) {
      results = null;
      error = String(reason);
    } finally {
      busy = false;
    }
  }
</script>

<section class="search" data-config-search>
  <form
    class="row"
    onsubmit={(event) => {
      event.preventDefault();
      void run();
    }}
  >
    <input
      name="config-search-query"
      placeholder="Search every host's latest configuration"
      aria-label="Search every host's latest configuration"
      bind:value={query}
      autocomplete="off"
      spellcheck="false"
    />
    <label title="Treat the text as a regular expression">
      <input type="checkbox" name="config-search-regex" bind:checked={regex} />
      Regex
    </label>
    <label title="Match upper and lower case as typed">
      <input
        type="checkbox"
        name="config-search-case"
        bind:checked={caseSensitive}
      />
      Match case
    </label>
    <button type="submit" data-config-action="search" disabled={busy || !query}
      >Search</button
    >
  </form>
  <p class="note">
    Looks at the newest version of each host only. Case is ignored unless "Match
    case" is on.
  </p>

  {#if error}
    <p class="error" role="alert" data-config-search-error>{error}</p>
  {/if}

  {#if results}
    <p
      class="note"
      data-config-search-summary
      data-count={results.matches.length}
      data-capped={results.capped}
    >
      {#if results.matches.length === 0}
        Nothing matches “{visible(searched)}” in the latest configuration of {results.hostsSearched}
        {results.hostsSearched === 1 ? "host" : "hosts"}.
      {:else}
        {results.matches.length}
        {results.matches.length === 1 ? "line" : "lines"} match “{visible(
          searched,
        )}”.
        {#if results.capped}
          Only the first {results.matches.length} are shown; make the search narrower
          to see the rest.
        {/if}
      {/if}
    </p>
    {#if results.unreadable.length > 0}
      <p class="error" data-config-search-unreadable>
        Could not read: {visible(results.unreadable.join("; "))}
      </p>
    {/if}
    <ul class="matches" data-config-search-results>
      {#each results.matches as match, index (index)}
        <li data-config-match data-host={match.host} data-line={match.line}>
          <div class="head">
            {#if onopen}
              <button
                type="button"
                class="link"
                data-config-match-open
                onclick={() => onopen?.(match.host)}
                >{visible(hostName(match.host))}</button
              >
            {:else}
              <strong>{visible(hostName(match.host))}</strong>
            {/if}
            <span class="meta">line {match.line}</span>
          </div>
          <div class="code">
            {#each match.before as line, i (i)}
              <div class="context">{visible(line)}</div>
            {/each}
            <div class="hit" data-config-match-text>{visible(match.text)}</div>
            {#each match.after as line, i (i)}
              <div class="context">{visible(line)}</div>
            {/each}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .search {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
    padding: var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    min-height: 0;
    overflow: auto;
    max-height: 45vh;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    align-items: center;
  }

  .row > input:not([type="checkbox"]) {
    flex: 1;
    min-width: 10rem;
    padding: var(--space-1) var(--space-2);
  }

  .row label {
    display: flex;
    gap: var(--space-1);
    align-items: center;
  }

  .matches {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .head {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
  }

  .link {
    min-height: 0;
    padding: 0;
    background: none;
    border: none;
    color: var(--accent);
    font-weight: var(--weight-semibold);
    text-decoration: underline;
  }

  .code {
    margin: 0;
    padding: var(--space-1) var(--space-2);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--surface);
    border-radius: var(--radius-sm);
  }

  .code div {
    min-height: 1.2em;
  }

  .context {
    color: var(--muted);
  }

  .hit {
    background: color-mix(in srgb, var(--accent) 25%, transparent);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-sm);
  }

  .note {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
