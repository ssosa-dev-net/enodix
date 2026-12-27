<script lang="ts">
  // What the hosts of a kept run answered to a command, as one table (#712):
  // sorted, filtered, saved as CSV. A host with no row says why, and each
  // host's name opens its text.
  import { save } from "@tauri-apps/plugin-dialog";
  import {
    exportRunTable,
    runTable,
    type RunTables,
    type WithoutTable,
  } from "./jobs";
  import type { WorkspaceRoot } from "./madeFor";
  import { cellText, columnText, shownRows, type Sort } from "./tableRows";
  import { visible } from "./visible";

  interface Props {
    workspace: WorkspaceRoot;
    run: string;
    /** Shows the text of a host. */
    onhost: (host: string) => void;
  }

  let { workspace, run, onhost }: Props = $props();

  /** The rows drawn at first, and with each "Show more". */
  const STEP = 300;
  /** The hosts named for a command that has no template. */
  const NAMED = 10;

  let found = $state.raw<RunTables | null>(null);
  let command = $state<string | null>(null);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let filter = $state("");
  let sort = $state.raw<Sort | null>(null);
  let drawn = $state(STEP);

  const table = $derived(found?.table ?? null);
  const rows = $derived(table ? shownRows(table.rows, filter, sort) : []);
  const unknown = $derived(found?.untabled.filter((c) => !c.unclear) ?? []);
  const unclear = $derived(found?.untabled.filter((c) => c.unclear) ?? []);
  const without = $derived([
    ...(table?.without ?? []),
    ...(found?.unread ?? []),
  ]);

  $effect(() => {
    const asked = command;
    let left = false;
    runTable(workspace, run, asked).then(
      (answer) => {
        if (left) return;
        found = answer;
        error = null;
        sort = null;
        drawn = STEP;
      },
      (reason) => {
        if (!left) error = String(reason);
      },
    );
    return () => (left = true);
  });

  /** Up, then down, then as the devices said it. */
  function sortBy(column: number) {
    if (sort?.column !== column) sort = { column, down: false };
    else sort = sort.down ? null : { column, down: true };
  }

  async function exportCsv(name: string) {
    notice = null;
    try {
      const path = await save({
        title: "Save the table as",
        defaultPath: `${name.replaceAll(/[^\w-]+/g, "-")}.csv`,
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (path === null) return;
      await exportRunTable(workspace, run, name, path);
      notice = `Saved to ${path}`;
      error = null;
    } catch (reason) {
      error = String(reason);
    }
  }
</script>

{#snippet missing(hosts: WithoutTable[])}
  <ul class="without" data-table-without={hosts.length}>
    {#each hosts as entry, index (index)}
      <li>
        <button type="button" class="link" onclick={() => onhost(entry.host)}
          >{visible(entry.name)}</button
        >
        <span class="note">{visible(entry.reason)}</span>
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet heading(column: number, name: string)}
  <th
    aria-sort={sort?.column !== column
      ? "none"
      : sort.down
        ? "descending"
        : "ascending"}
  >
    <button
      type="button"
      data-table-sort={name}
      title="Sort by this column"
      onclick={() => sortBy(column)}
      >{visible(columnText(name))}<span class="arrow" aria-hidden="true"
        >{sort?.column !== column ? "" : sort.down ? "▼" : "▲"}</span
      ></button
    >
  </th>
{/snippet}

<section class="tables" data-run-table={table?.name ?? ""}>
  {#if found === null}
    {#if error === null}<p class="note">Reading the output…</p>{/if}
  {:else}
    {#each found.problems as problem (problem)}
      <p class="error" data-table-problem>{visible(problem)}</p>
    {/each}
    {#if table === null}
      <p class="note" data-table-none>
        {#if unknown.length > 0}
          enodix has no template for what these hosts were asked ({unknown
            .slice(0, 5)
            .map(({ typed }) => visible(typed))
            .join(", ")}{unknown.length > 5 ? "…" : ""}), so there is no table
          of it. You can add your own in the workspace's
          <code>_templates</code> folder.
        {:else if unclear.length === 0}
          There is no output to make a table of.
        {/if}
      </p>
      {#each unclear as { typed } (typed)}
        <p class="note" data-table-unclear>
          <code>{visible(typed)}</code> is short for several commands: type more of
          it to get a table.
        </p>
      {/each}
    {:else}
      <div class="bar">
        {#if found.commands.length > 1}
          <select
            name="run-table-command"
            aria-label="Command"
            value={table.name}
            onchange={(event) => (command = event.currentTarget.value)}
          >
            {#each found.commands as entry (entry.name)}
              <option value={entry.name}>{entry.name}</option>
            {/each}
          </select>
        {:else}
          <strong>{table.name}</strong>
        {/if}
        <input
          name="run-table-filter"
          placeholder="Filter the rows"
          aria-label="Filter the rows"
          autocomplete="off"
          spellcheck="false"
          bind:value={filter}
        />
        <span class="note" data-table-count={rows.length}
          >{rows.length === table.rows.length
            ? `${rows.length} ${rows.length === 1 ? "row" : "rows"}`
            : `${rows.length} of ${table.rows.length} rows`}</span
        >
        <button
          type="button"
          data-table-export
          title="Save every row as a CSV file, also those filtered out"
          onclick={() => exportCsv(table.name)}>Save as CSV…</button
        >
      </div>
      {#if table.rows.length > 0}
        <div class="scroll">
          <table>
            <thead>
              <tr>
                {@render heading(-1, "host")}
                {#each table.columns as name, column (name)}
                  {@render heading(column, name)}
                {/each}
              </tr>
            </thead>
            <tbody>
              {#each rows.slice(0, drawn) as row, index (index)}
                <tr data-table-row={row.host}>
                  <th scope="row"
                    ><button
                      type="button"
                      class="link"
                      title="Show what it answered"
                      onclick={() => onhost(row.host)}
                      >{visible(row.name)}</button
                    ></th
                  >
                  {#each row.cells as cell, column (column)}
                    <td>{visible(cellText(cell))}</td>
                  {/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
      {#if rows.length > drawn}
        <button type="button" data-table-more onclick={() => (drawn += STEP)}
          >Show more ({rows.length - drawn} not shown)</button
        >
      {/if}
      {#if table.more > 0}
        <p class="note" data-table-cut>
          {table.more} more rows are not shown here: the CSV file has them all.
        </p>
      {/if}
      {#if table.emptyColumns.length > 0}
        <details class="note">
          <summary
            >{table.emptyColumns.length === 1
              ? "1 column is empty for every host and left out"
              : `${table.emptyColumns.length} columns are empty for every host and left out`}</summary
          >
          {table.emptyColumns.map(columnText).join(", ")}
        </details>
      {/if}
      {#if found.untabled.length > 0}
        <details class="note" data-table-untabled={found.untabled.length}>
          <summary>Commands without a template</summary>
          <ul>
            {#each found.untabled as { typed, unclear, hosts } (`${typed} ${unclear}`)}
              <li>
                <code>{visible(typed)}</code>:
                {hosts.slice(0, NAMED).map(visible).join(", ")}{hosts.length >
                NAMED
                  ? ` and ${hosts.length - NAMED} more`
                  : ""}{unclear ? " (short for several commands)" : ""}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
    {/if}
    {#if without.length > 0}
      <p class="head">
        {without.length === 1
          ? "1 host has no table"
          : `${without.length} hosts have no table`}
      </p>
      {@render missing(without)}
    {/if}
  {/if}
  {#if notice}
    <p class="note" data-table-notice>{notice}</p>
  {/if}
  {#if error}
    <p class="error" role="alert" data-table-error>{error}</p>
  {/if}
</section>

<style>
  .tables {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
    min-width: 0;
  }

  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    width: 100%;
  }

  .bar input {
    flex: 1;
    min-width: 10rem;
  }

  .scroll {
    box-sizing: border-box;
    width: 100%;
    max-height: 60vh;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  table {
    border-collapse: collapse;
    font-variant-numeric: tabular-nums;
  }

  th,
  td {
    max-width: 28rem;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    font-weight: inherit;
    text-align: left;
    vertical-align: top;
    white-space: nowrap;
  }

  td {
    white-space: pre-wrap;
    overflow-wrap: break-word;
  }

  thead th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--surface);
  }

  thead button {
    min-height: 0;
    padding: 0;
    border: none;
    border-radius: 0;
    font-weight: var(--weight-semibold);
  }

  .arrow {
    width: 1em;
    font-size: var(--text-xs);
  }

  .link {
    min-height: 0;
    padding: 0;
    border: none;
    background: none;
    color: var(--accent, inherit);
    text-decoration: underline;
  }

  .without {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .without li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-2);
  }

  p {
    margin: 0;
  }

  .head {
    font-weight: var(--weight-semibold);
  }

  .note {
    color: var(--muted);
    line-height: 1.5;
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
