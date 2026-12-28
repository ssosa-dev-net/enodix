<script lang="ts" module>
  import type { Component } from "svelte";

  /** Something the palette does besides connecting and sending snippets
   * (#76): open a side view or a view tab, create, import, switch. */
  export interface PaletteAction {
    /** Its marker: `[data-palette-command=<id>]`. */
    id: string;
    /** Its name, as listed and searched. */
    label: string;
    /** More words that find it. */
    words: string;
    /** What it does, beside its name (a shortcut, say). */
    detail: string;
    icon: Component<{ size?: number; "aria-hidden"?: boolean | "true" }>;
    /** Listed, but cannot be used now: `detail` says why. */
    blocked?: boolean;
    /** Listed as the palette opens, before anything is typed. */
    opening?: boolean;
    run: () => void;
  }

  /** The actions matching `query`: every typed word is part of the label
   * or the words (none for an empty query). Those whose label begins with
   * what is typed come first, then those with every word in the label. */
  export function matchActions(
    actions: readonly PaletteAction[],
    query: string,
  ): PaletteAction[] {
    const typed = query.trim().toLowerCase();
    const words = typed.split(/\s+/).filter(Boolean);
    if (words.length === 0) return [];
    const rank = (action: PaletteAction) => {
      const label = action.label.toLowerCase();
      if (label.startsWith(typed)) return 0;
      if (words.every((word) => label.includes(word))) return 1;
      const text = `${label} ${action.words.toLowerCase()}`;
      return words.every((word) => text.includes(word)) ? 2 : 3;
    };
    return actions
      .map((action) => ({ action, rank: rank(action) }))
      .filter((each) => each.rank < 3)
      .sort((a, b) => a.rank - b.rank)
      .map((each) => each.action);
  }
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import Plug from "@lucide/svelte/icons/plug";
  import { looksLikeAddress } from "./address.svelte";
  import RoleIcon from "./RoleIcon.svelte";
  import {
    fieldLabel,
    hostRole,
    hostSafety,
    inventory,
    revealHost,
  } from "./inventory.svelte";
  import { keysNow } from "./keys";
  import { ignoreHeld } from "./overWindow";
  import { recentHosts } from "./recentHosts";
  import {
    findHost,
    findSnippets,
    parentPath,
    searchHosts,
    type Host,
    type SearchHit,
    type SearchResults,
    type Snippet,
  } from "./workspace";

  interface Props {
    onconnect: (host: Host) => void;
    /** Sends the snippet called so to the active session. */
    onsnippet: (name: string) => void;
    /** The session snippets go to, by name; null: none. */
    target: string | null;
    /** The actions it lists after the hosts. */
    actions: readonly PaletteAction[];
    /** Whether Shift+Enter shows the host in the Hosts view; without one
     * (a session window, #88) it connects. */
    reveals?: boolean;
    /** What is typed as it opens (">": the snippets). */
    initial?: string;
    /** Opens quick connect with this address filled in. Not given: the
     * window has no quick connect. */
    onaddress?: (address: string) => void;
    onclose: () => void;
  }

  let {
    onconnect,
    onsnippet,
    target,
    actions,
    reveals = true,
    initial = "",
    onaddress,
    onclose,
  }: Props = $props();

  /** A query starting with this searches the snippets instead of hosts. */
  const SNIPPET_PREFIX = ">";

  /** The most hits shown at once. */
  const LIMIT = 50;
  /** The most hosts listed before anything is typed. */
  const FIRST_HOSTS = 6;

  let query = $state(untrack(() => initial));
  let results = $state<SearchResults | null>(null);
  /** The query `results` answer, which lags while the core answers. */
  let answered = $state<string | null>(null);
  let active = $state(0);
  /** The snippets found, when the query searches snippets; else null. */
  let snippetHits = $state<Snippet[] | null>(null);
  const snippetMode = $derived(query.startsWith(SNIPPET_PREFIX));
  /** Whether nothing is typed yet: it lists where one probably goes. */
  const opening = $derived(query.trim() === "");
  /** The actions matching the query; as it opens, those that fit the
   * session in front. */
  const commands = $derived(
    snippetMode
      ? []
      : opening
        ? actions.filter((action) => action.opening)
        : matchActions(actions, query),
  );
  /** The hosts connected to last that are still there. */
  const recent = $derived.by<SearchHit[]>(() => {
    const workspace = inventory.workspace;
    if (!workspace) return [];
    return recentHosts(workspace.root)
      .flatMap((id) => {
        const host = findHost(workspace.tree, id);
        return host
          ? [{ id, name: host.name, address: host.address, matches: [] }]
          : [];
      })
      .slice(0, FIRST_HOSTS);
  });
  /** The hosts listed (before the commands). */
  const hits = $derived(
    snippetHits
      ? []
      : opening && recent.length > 0
        ? recent
        : opening
          ? (results?.hits.slice(0, FIRST_HOSTS) ?? [])
          : (results?.hits ?? []),
  );
  const hostCount = $derived(hits.length);
  let list = $state<HTMLElement>();
  let input = $state<HTMLInputElement>();

  // Take the keyboard from whatever had it (the terminal, say).
  const keys = keysNow();
  $effect(() => {
    input?.focus();
  });

  /** Closed with nothing chosen: the keyboard goes back to what had it. */
  async function cancel() {
    ignoreHeld();
    onclose();
    await tick();
    keys.giveBack();
  }

  // Every keystroke asks the core's index; a late answer to an older query
  // is dropped.
  $effect(() => {
    const typed = query;
    void inventory.workspace;
    let stale = false;
    /** Shows an answer. To a query answered before, asked again as the
     * workspace changed, the line stays on what it was on (a host: see
     * `shown`). */
    const put = (found: () => void) => {
      const again = answered === typed;
      const on = snippetHits?.[active]?.name;
      if (again) keepCommand();
      found();
      if (again && on !== undefined)
        active = snippetHits?.findIndex(({ name }) => name === on) ?? -1;
    };
    const search = typed.startsWith(SNIPPET_PREFIX)
      ? findSnippets(typed.slice(SNIPPET_PREFIX.length)).then((found) => {
          if (stale) return;
          put(() => {
            snippetHits = found.slice(0, LIMIT);
            results = null;
          });
        })
      : searchHosts(typed, LIMIT).then((found) => {
          if (stale) return;
          put(() => {
            results = found;
            snippetHits = null;
          });
        });
    search
      .then(() => {
        if (stale) return;
        // The hosts it opens on did not wait for the core: a line chosen
        // there meanwhile stays.
        if (
          answered !== typed &&
          (answered !== null || recent.length === 0 || typed.trim() !== "")
        ) {
          active = 0;
          onCommand = null;
        }
        answered = typed;
      })
      .catch((error) => {
        if (!stale) inventory.editError = String(error);
      });
    return () => {
      stale = true;
    };
  });

  /** The first field that matched, if it is not the name or address. */
  function detail(hit: SearchHit) {
    const other = hit.matches.find(
      (match) => match.field !== "name" && match.field !== "address",
    );
    return other ? `${fieldLabel(other.field)}: ${other.value}` : null;
  }

  function connect(hit: SearchHit) {
    const tree = inventory.workspace?.tree;
    const host = tree ? findHost(tree, hit.id) : null;
    onclose();
    if (host) onconnect(host);
  }

  async function show(hit: SearchHit) {
    onclose();
    revealHost(hit.id);
    await tick();
    const row = document.querySelector<HTMLElement>(
      `nav [data-host="${CSS.escape(hit.id)}"]`,
    );
    row?.scrollIntoView({ block: "nearest" });
    row?.focus();
  }

  function send(snippet: Snippet) {
    onclose();
    onsnippet(snippet.name);
  }

  async function run(action: PaletteAction) {
    if (action.blocked) return;
    keys.leave();
    onclose();
    action.run();
    // An action that opens nothing (a theme, say): the keyboard goes back
    // to what had it. One that opens something has it by the next frame.
    await tick();
    requestAnimationFrame(() => keys.giveBack());
  }

  /** An address typed that no host has: connected to as it is. */
  const typedAddress = $derived.by(() => {
    if (!onaddress || snippetMode || results?.total !== 0) return null;
    const typed = query.trim();
    return looksLikeAddress(typed) ? typed : null;
  });

  function reach(address: string) {
    onclose();
    onaddress?.(address);
  }

  /** Whether the lines shown are those of the query as typed now. The hosts
   * connected to last, on which it opens, need no answer. */
  const upToDate = () =>
    answered === query || (answered === null && opening && recent.length > 0);

  /** The command on the active line. The commands follow the session in
   * front, which can end meanwhile: the line stays on its command, or on
   * none if that is gone. */
  let onCommand: string | null = null;
  function keepCommand() {
    onCommand = commands[active - hostCount]?.id ?? null;
  }
  $effect.pre(() => {
    const listed = commands;
    const hosts = hostCount;
    untrack(() => {
      if (onCommand === null || !upToDate()) return;
      const at = listed.findIndex((command) => command.id === onCommand);
      active = at === -1 ? 0 : hosts + at;
      if (at === -1) onCommand = null;
    });
  });

  /** The hosts last listed for a query, while its lines were shown. As the
   * list changes under the same query, the line stays on its host, or on
   * nothing (-1) if that is gone: Enter never takes another one instead. */
  let shown: { query: string; hits: SearchHit[] } | null = null;
  $effect.pre(() => {
    const now = { query, hits };
    if (!upToDate()) return;
    untrack(() => {
      const id = shown?.query === query ? shown.hits[active]?.id : undefined;
      if (id !== undefined && shown?.hits !== now.hits)
        active = now.hits.findIndex((hit) => hit.id === id);
      shown = now;
    });
  });

  /** The pointer is on the line `index`. */
  function point(index: number) {
    active = index;
    keepCommand();
  }

  async function move(by: number) {
    const count =
      snippetHits?.length ??
      hostCount + commands.length + (typedAddress ? 1 : 0);
    if (count === 0) return;
    active =
      active === -1 && by < 0 ? count - 1 : (active + by + count) % count;
    keepCommand();
    await tick();
    list
      ?.querySelector(`[data-index="${active}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }

  /** The chosen hit, for the query as typed now: if Enter beats the
   * answer to the last keystroke, the best hit of a fresh search. */
  async function chosen(): Promise<SearchHit | undefined> {
    if (upToDate()) return hits[active];
    return (await searchHosts(query, 1)).hits[0];
  }

  /** The same for a snippet search. */
  async function chosenSnippet(): Promise<Snippet | undefined> {
    if (answered === query) return snippetHits?.[active];
    return (await findSnippets(query.slice(SNIPPET_PREFIX.length)))[0];
  }

  async function onkeydown(event: KeyboardEvent) {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      move(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      move(-1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (snippetMode) {
        const snippet = await chosenSnippet();
        if (snippet && target !== null) send(snippet);
        return;
      }
      // A command chosen (they follow the hosts listed).
      if (typedAddress && upToDate() && active === commands.length) {
        reach(typedAddress);
        return;
      }
      const command = upToDate() ? commands[active - hostCount] : undefined;
      if (command) {
        run(command);
        return;
      }
      // What the line was on is gone.
      if (upToDate() && active === -1) return;
      const reveal = event.shiftKey && reveals;
      const hit = await chosen();
      if (!hit) {
        // No host matches: the first command, if one does.
        if (commands[0]) run(commands[0]);
        else if (onaddress && looksLikeAddress(query.trim()))
          reach(query.trim());
        return;
      }
      if (reveal) show(hit);
      else connect(hit);
    } else if (event.key === "Escape") {
      event.preventDefault();
      void cancel();
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="backdrop"
  onclick={(event) => {
    if (event.target === event.currentTarget) void cancel();
  }}
>
  <div
    class="palette"
    role="dialog"
    aria-modal="true"
    aria-label="Search hosts"
  >
    <input
      bind:this={input}
      name="palette-query"
      placeholder="Search hosts and actions; > for snippets"
      bind:value={query}
      {onkeydown}
      autocomplete="off"
      spellcheck="false"
      role="combobox"
      aria-expanded="true"
      aria-controls="palette-results"
      aria-activedescendant={(snippetHits?.length ??
      hostCount + commands.length + (typedAddress ? 1 : 0))
        ? `palette-hit-${active}`
        : undefined}
    />
    <ul id="palette-results" role="listbox" bind:this={list}>
      {#each snippetHits ?? [] as snippet, index (snippet.name)}
        <li
          id="palette-hit-{index}"
          role="option"
          aria-selected={index === active}
          aria-disabled={target === null}
          class:active={index === active}
          data-index={index}
          data-snippet-hit={snippet.name}
          onclick={() => {
            if (target !== null) send(snippet);
          }}
          onpointermove={() => point(index)}
        >
          <span class="icon" aria-hidden="true">&gt;</span>
          <span class="name">{snippet.name}</span>
          <span class="detail">{snippet.text.split(/\r?\n/)[0]}</span>
          {#if snippet.group}<span class="folder">{snippet.group}</span>{/if}
        </li>
      {/each}
      {#if opening && hostCount > 0}
        <li class="group" role="presentation">
          {recent.length > 0 ? "Recent hosts" : "Hosts"}
        </li>
      {/if}
      {#each hits as hit, index (hit.id)}
        {@const role = hostRole(hit.id)}
        {@const folder = parentPath(hit.id)}
        {@const more = detail(hit)}
        {@const environment = hostSafety(hit.id)?.environment}
        <li
          id="palette-hit-{index}"
          role="option"
          aria-selected={index === active}
          class:active={index === active}
          data-index={index}
          data-hit={hit.id}
          onclick={() => connect(hit)}
          onpointermove={() => point(index)}
        >
          <span class="icon">
            {#if role}<RoleIcon {role} />{/if}
          </span>
          <span class="name">{hit.name}</span>
          <span class="address">{hit.address}</span>
          {#if environment}<span
              class="environment {environment}"
              data-palette-environment={environment}>{environment}</span
            >{/if}
          {#if more}<span class="detail">{more}</span>{/if}
          {#if folder}<span class="folder">{folder}</span>{/if}
        </li>
      {/each}
      {#if opening && commands.length > 0 && !snippetHits}
        <li class="group" role="presentation">This session</li>
      {/if}
      {#each commands as command, offset (command.id)}
        {@const index = hostCount + offset}
        {@const Icon = command.icon}
        <li
          id="palette-hit-{index}"
          role="option"
          aria-selected={index === active}
          aria-disabled={command.blocked}
          class:active={index === active}
          class:blocked={command.blocked}
          data-index={index}
          data-palette-command={command.id}
          onclick={() => run(command)}
          onpointermove={() => point(index)}
        >
          <span class="icon"><Icon size={14} aria-hidden="true" /></span>
          <span class="name">{command.label}</span>
          <span class="detail">{command.detail}</span>
        </li>
      {/each}
      {#if typedAddress}
        {@const index = commands.length}
        <li
          id="palette-hit-{index}"
          role="option"
          aria-selected={index === active}
          class:active={index === active}
          data-index={index}
          data-palette-address={typedAddress}
          onclick={() => reach(typedAddress)}
          onpointermove={() => point(index)}
        >
          <span class="icon"><Plug size={14} aria-hidden="true" /></span>
          <span class="name">Connect to {typedAddress}…</span>
          <span class="detail">No host of the workspace has this address</span>
        </li>
      {/if}
    </ul>
    {#if results && results.total === 0 && commands.length === 0 && !typedAddress}
      <p class="empty">No host or action matches.</p>
    {/if}
    {#if snippetHits && snippetHits.length === 0}
      <p class="empty">No snippet matches.</p>
    {:else if snippetHits && target === null}
      <p class="empty">Open a session to send snippets to it.</p>
    {/if}
    <footer>
      <span>
        {#if snippetHits}
          {snippetHits.length === 1
            ? "1 snippet"
            : `${snippetHits.length} snippets`}
        {:else if results && !opening && results.total > results.hits.length}
          {results.hits.length} of {results.total} hosts
        {:else if results && !opening && results.total > 0}
          {results.total === 1 ? "1 host" : `${results.total} hosts`}
        {/if}
      </span>
      <span class="keys">
        {#if snippetMode}
          <kbd>Enter</kbd> send{target === null ? "" : ` to ${target}`} ·
          <kbd>Esc</kbd> close
        {:else}
          {#if hostCount > active}
            <kbd>Enter</kbd> connect · <kbd>Shift+Enter</kbd> show in tree ·
          {:else}
            <kbd>Enter</kbd> choose ·
          {/if}
          <kbd>&gt;</kbd> snippets · <kbd>Esc</kbd> close
        {/if}
      </span>
    </footer>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 22;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding: 12vh var(--space-4) var(--space-4);
    background: var(--backdrop);
  }

  .palette {
    width: min(38rem, 100%);
    max-height: 70vh;
    display: flex;
    flex-direction: column;
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    overflow: hidden;
  }

  input {
    margin: var(--space-2);
    padding-inline: var(--space-2);
    font-size: var(--text-md);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0 0 var(--space-1);
    overflow: auto;
    min-height: 0;
  }

  li {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-3);
    font-size: var(--text-sm);
    cursor: pointer;
    white-space: nowrap;
  }

  li.group {
    padding-top: var(--space-2);
    color: var(--muted);
    font-size: var(--text-xs);
    cursor: default;
  }

  li.blocked {
    color: var(--muted);
    cursor: default;
  }

  li.active {
    background: var(--selected);
    box-shadow: inset 2px 0 var(--accent);
  }

  .icon {
    width: 1rem;
    flex: none;
  }

  /* An icon has no baseline of its own: it sits in the middle of the row. */
  .icon:has(:global(svg)) {
    align-self: center;
    display: flex;
  }

  .name {
    font-weight: var(--weight-semibold);
  }

  .address,
  .detail,
  .folder {
    color: var(--muted);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .environment {
    flex: none;
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  .environment.production {
    color: var(--env-production-text);
  }

  .environment.staging {
    color: var(--env-staging);
  }

  .environment.lab {
    color: var(--env-lab);
  }

  .folder {
    margin-left: auto;
    padding-left: var(--space-2);
  }

  .empty {
    margin: 0 var(--space-3) var(--space-2);
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  footer {
    display: flex;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-1-5) var(--space-3);
    border-top: 1px solid var(--border);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  kbd {
    font-family: inherit;
    color: var(--text);
  }
</style>
