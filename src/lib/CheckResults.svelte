<script lang="ts">
  // What one rule found on its hosts (#710): the hosts that failed with each
  // thing that is wrong, then those not checked and the exceptions with why,
  // and those that passed as names. A finding opens the backup at its line.
  import { SvelteSet } from "svelte/reactivity";
  import type { HostResult, Outcome, RuleReport } from "./checks";
  import {
    inventory,
    openConfigAt,
    openConfigHistory,
  } from "./inventory.svelte";
  import { versionTime, type BackedUpHost } from "./jobs";
  import { visible } from "./visible";
  import { allHosts } from "./workspace";

  interface Props {
    report: RuleReport;
    backups: BackedUpHost[];
    /** Only the hosts whose name or path has this text. */
    query?: string;
    /** Makes an exception of a host; not offered without it. */
    onexcept?: (host: string, reason: string) => Promise<boolean>;
  }

  let { report, backups, query = "", onexcept }: Props = $props();

  /** How many hosts of a kind show before "Show all". */
  const SHOWN = 100;
  const GROUPS: { outcome: Outcome; title: string }[] = [
    { outcome: "failed", title: "Failed" },
    { outcome: "notChecked", title: "Not checked" },
    { outcome: "excepted", title: "Exceptions" },
    { outcome: "passed", title: "Passed" },
  ];

  const names = $derived(
    new Map(
      inventory.workspace
        ? allHosts(inventory.workspace.tree).map(({ id, name }) => [id, name])
        : [],
    ),
  );
  const kept = $derived(new Map(backups.map((entry) => [entry.host, entry])));
  const nameOf = (id: string) => names.get(id) ?? id;

  const found = $derived.by(() => {
    const words = query.trim().toLowerCase();
    const matches = ({ host }: HostResult) =>
      words === "" ||
      host.toLowerCase().includes(words) ||
      nameOf(host).toLowerCase().includes(words);
    const results = report.results.filter(matches);
    return GROUPS.map((group) => ({
      ...group,
      results: results.filter(({ outcome }) => outcome === group.outcome),
    })).filter(({ results }) => results.length > 0);
  });
  const all = new SvelteSet<Outcome>();

  /** The host an exception is being made of, and why. */
  let excepting = $state<{ host: string; reason: string } | null>(null);
  let saving = $state(false);

  async function except() {
    if (!excepting || !onexcept || saving || !excepting.reason.trim()) return;
    saving = true;
    const done = await onexcept(excepting.host, excepting.reason.trim());
    saving = false;
    if (done) excepting = null;
  }

  function open(host: string, line: number | null) {
    const backup = kept.get(host);
    if (backup && line !== null) openConfigAt(host, backup.newest, line);
    else openConfigHistory(host);
  }
</script>

{#snippet hostLink(host: string)}
  <button
    type="button"
    class="link name"
    title="{visible(host)}: open its config history"
    onclick={() => openConfigHistory(host)}>{visible(nameOf(host))}</button
  >
{/snippet}

<div class="results" data-check-results={report.rule}>
  {#each found as { outcome, title, results } (outcome)}
    <section data-check-group={outcome} class={outcome}>
      <h4>{title} ({results.length})</h4>
      {#if outcome === "passed"}
        <p class="names">
          {#each all.has(outcome) ? results : results.slice(0, SHOWN) as result (result.host)}
            <span data-check-host={result.host}
              >{@render hostLink(result.host)}</span
            >
          {/each}
        </p>
      {:else}
        <ul>
          {#each all.has(outcome) ? results : results.slice(0, SHOWN) as result (result.host)}
            {@const backup = kept.get(result.host)}
            <li data-check-host={result.host} data-check-outcome={outcome}>
              <div class="head">
                {@render hostLink(result.host)}
                {#if backup}
                  <span class="meta"
                    >backup of {versionTime(backup.lastBackup)}</span
                  >
                {/if}
                {#if result.new}
                  <span
                    class="new"
                    data-check-new
                    title="It passed with the version before the last backup"
                    >new</span
                  >
                {/if}
                {#if result.reason}
                  <span class="meta">{visible(result.reason)}</span>
                {/if}
                {#if outcome === "failed" && onexcept && excepting?.host !== result.host}
                  <button
                    type="button"
                    class="small"
                    data-check-except={result.host}
                    title="Leave this host out of the rule, with the reason"
                    onclick={() =>
                      (excepting = { host: result.host, reason: "" })}
                    >Make an exception…</button
                  >
                {/if}
              </div>
              {#each result.findings as finding, index (index)}
                <div class="finding" data-check-finding>
                  <span>{visible(finding.message)}</span>
                  {#if finding.line !== null}
                    <button
                      type="button"
                      class="link"
                      data-check-line={finding.line}
                      title="Open the backup at this line"
                      onclick={() => open(result.host, finding.line)}
                      >line {finding.line}</button
                    >
                  {/if}
                </div>
              {/each}
              {#if result.more > 0}
                <div class="finding meta">and {result.more} more</div>
              {/if}
              {#if excepting?.host === result.host}
                <form
                  class="except"
                  onsubmit={(event) => {
                    event.preventDefault();
                    void except();
                  }}
                >
                  <!-- svelte-ignore a11y_autofocus -->
                  <input
                    name="check-exception-reason"
                    aria-label="Why {visible(
                      nameOf(result.host),
                    )} is an exception"
                    placeholder="Why it is an exception"
                    autocomplete="off"
                    autofocus
                    bind:value={excepting.reason}
                  />
                  <button
                    type="submit"
                    data-check="except"
                    disabled={saving || !excepting.reason.trim()}
                    >Make an exception</button
                  >
                  <button type="button" onclick={() => (excepting = null)}
                    >Cancel</button
                  >
                </form>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if results.length > SHOWN && !all.has(outcome)}
        <button
          type="button"
          class="small"
          data-check-all={outcome}
          onclick={() => all.add(outcome)}>Show all {results.length}</button
        >
      {/if}
    </section>
  {:else}
    <p class="meta">
      {report.results.length === 0
        ? "The rule is for no host of the workspace."
        : "No host matches."}
    </p>
  {/each}
</div>

<style>
  .results,
  section,
  ul {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }

  .results {
    font-size: var(--text-sm);
  }

  h4,
  p {
    margin: 0;
  }

  h4 {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .failed h4 {
    color: var(--danger);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    width: 100%;
  }

  li {
    width: 100%;
    display: grid;
    gap: var(--space-0-5);
  }

  .head,
  .names,
  .except {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-1) var(--space-2);
  }

  .except input {
    flex: 1;
    min-width: 12rem;
  }

  .finding {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-2);
    padding-left: var(--space-3);
    overflow-wrap: anywhere;
  }

  .finding > span {
    min-width: 0;
  }

  .meta {
    color: var(--muted);
  }

  .new {
    color: var(--danger);
    font-weight: var(--weight-semibold);
  }

  .name {
    font-weight: var(--weight-medium);
  }

  .link {
    min-height: 0;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    text-align: left;
    text-decoration: underline;
    cursor: pointer;
  }

  .small {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
  }
</style>
