<script lang="ts" generics="Entry extends ServerLogLine">
  // The log of a temporary server (#137), TFTP, SFTP or FTP, newest first, and
  // what ended it. Its markers are named after the server:
  // `data-tftp-log-row`, `data-sftp-outcome`...
  import { timeOfDay } from "./when";
  import {
    ENDED_TEXT,
    type ServerEnd,
    type ServerLogLine,
    type ServerMarker,
  } from "./serve";

  interface Props {
    /** The markers' prefix. */
    marker: ServerMarker;
    /** The server, running or the last one stopped. */
    last: { address: string; ended: ServerEnd | null; log: Entry[] };
    /** The "Request" column's text of a line. */
    operation: (entry: Entry) => string;
    /** The "Result" column's text of a line. */
    outcome: (entry: Entry) => string;
    /** What a log line without any yet says. */
    empty: string;
  }

  let { marker, last, operation, outcome, empty }: Props = $props();

  function mark(what: string, value: string): Record<string, string> {
    return { [`data-${marker}-${what}`]: value };
  }

  function time(at: number): string {
    return timeOfDay(new Date(at));
  }
</script>

{#if last.ended}
  <p class="ended" {...mark("ended", last.ended)}>
    {ENDED_TEXT[last.ended]} (it listened on {last.address}).
  </p>
{/if}
<div class="log" {...mark("log", "")}>
  {#if last.log.length === 0}
    <p class="empty">{empty}</p>
  {:else}
    <table>
      <thead>
        <tr>
          <th>Time</th>
          <th>From</th>
          <th>Request</th>
          <th>File</th>
          <th>Result</th>
        </tr>
      </thead>
      <tbody>
        {#each [...last.log].reverse() as entry (entry.id)}
          <tr
            {...mark("log-row", entry.file)}
            {...mark("outcome", entry.outcome.state)}
          >
            <td>{time(entry.at)}</td>
            <td>{entry.peer}</td>
            <td>{operation(entry)}</td>
            <td class="file">{entry.file}</td>
            <td
              class:bad={entry.outcome.state === "refused" ||
                entry.outcome.state === "failed"}>{outcome(entry)}</td
            >
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</div>

<style>
  p {
    margin: 0;
  }

  .ended,
  .empty {
    color: var(--muted);
  }

  .file {
    overflow-wrap: anywhere;
  }

  .log {
    min-height: 0;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .log .empty {
    padding: var(--space-2);
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-xs);
  }

  th,
  td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }

  th {
    position: sticky;
    top: 0;
    background: var(--dialog);
    color: var(--muted);
    font-weight: var(--weight-semibold);
  }

  td.bad {
    color: var(--danger);
  }
</style>
