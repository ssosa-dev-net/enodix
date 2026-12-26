<script lang="ts">
  // Ping or traceroute in the Network tools tab (#685). It goes from this
  // computer straight to the address: for a host reached another way
  // (`host.warning`) that is said over the results, before and after. What
  // happens is the core's; this only shows it.
  import { onDestroy } from "svelte";
  import Button from "./Button.svelte";
  import {
    shownMillis,
    startProbe,
    stopProbe,
    type Answer,
    type Family,
    type HostTarget,
    type ProbeEvent,
    type Tally,
  } from "./probes.svelte";

  interface Props {
    kind: "ping" | "trace";
    /** The tab's host; null: none, or not read yet. */
    host: HostTarget | null;
  }

  let { kind, host }: Props = $props();

  /** The pings kept on screen. */
  const KEPT = 200;
  /** Each hop's tries, as the core makes them. */
  const TRIES = [0, 1, 2];

  /** What the user typed; null: the host's address. */
  let typed = $state<string | null>(null);
  const target = $derived(typed ?? host?.address ?? "");
  const warning = $derived(
    host && target.trim() === host.address ? host.warning : null,
  );
  let family = $state<Family>("any");
  let count = $state<number | null>(5);
  let untilStopped = $state(false);

  interface Run {
    /** Null until the shell has said it. */
    id: number | null;
    /** Where to, as it was asked. */
    target: string;
    /** The warning that held when it started. */
    warning: string | null;
    address: string | null;
    note: string | null;
    pings: { number: number; answer: Answer }[];
    tally: Tally | null;
    /** By hop from 1, then by try. */
    hops: Answer[][];
    end: { failed: boolean; summary: string } | null;
  }
  let run = $state<Run | null>(null);
  const running = $derived(run !== null && run.end === null);

  function heard(mine: Run, event: ProbeEvent) {
    switch (event.kind) {
      case "started":
        mine.address = event.address;
        mine.note = event.note;
        break;
      case "ping":
        mine.pings.push({ number: event.number, answer: event.answer });
        if (mine.pings.length > KEPT) mine.pings.shift();
        mine.tally = event.tally;
        break;
      case "hop":
        // Not `??=` and a push in one: that fills a list nobody shows.
        if (!mine.hops[event.hop - 1]) mine.hops[event.hop - 1] = [];
        mine.hops[event.hop - 1].push(event.answer);
        break;
      case "finished":
        mine.end = event;
        break;
    }
  }

  async function start() {
    run = {
      id: null,
      target: target.trim(),
      warning,
      address: null,
      note: null,
      pings: [],
      tally: null,
      hops: [],
      end: null,
    };
    const mine = run;
    try {
      mine.id = await startProbe(
        kind === "ping"
          ? { target, family, kind, count: untilStopped ? null : (count ?? 0) }
          : { target, family, kind },
        (event) => heard(mine, event),
      );
      // Closed, or stopped, before it had an id.
      if (gone || mine.end) await stopProbe(mine.id);
    } catch (error) {
      mine.end = { failed: true, summary: String(error) };
    }
  }

  /** Starts it for the tab's host: the user chose it in the host's menu or
   * in the palette. A run to that address goes on, one to another ends. Never
   * for a host with a warning: the user starts that one here. */
  export function startForHost() {
    if (!host || host.warning !== null) return;
    typed = null;
    if (running && run?.target === host.address) return;
    stop();
    void start();
  }

  function stop() {
    if (!run || run.end) return;
    if (run.id !== null) void stopProbe(run.id);
    else run.end = { failed: false, summary: "Stopped." };
  }

  let gone = false;
  onDestroy(() => {
    gone = true;
    if (run && !run.end && run.id !== null) void stopProbe(run.id);
  });

  /** Everyone who answered at one hop: packets can take different ways. */
  function answerers(tries: Answer[]): string[] {
    const from = tries.flatMap((answer) =>
      answer.kind !== "silent" && answer.from !== null ? [answer.from] : [],
    );
    return [...new Set(from)];
  }
</script>

<section>
  <form
    onsubmit={(event) => {
      event.preventDefault();
      if (!running) void start();
    }}
  >
    <label class="target">
      <span>Address or name</span>
      <input
        name={`${kind}-target`}
        spellcheck="false"
        autocomplete="off"
        placeholder="10.0.0.1, 2001:db8::1 or r1.example.net"
        bind:value={() => target, (value) => (typed = value)}
      />
    </label>
    <label>
      <span>Use</span>
      <select name={`${kind}-family`} bind:value={family}>
        <option value="any">IPv4 or IPv6</option>
        <option value="v4">IPv4 only</option>
        <option value="v6">IPv6 only</option>
      </select>
    </label>
    {#if kind === "ping"}
      <label>
        <span>Times</span>
        <input
          class="count"
          name="ping-count"
          type="number"
          min="1"
          max="1000"
          required={!untilStopped}
          disabled={untilStopped}
          bind:value={count}
        />
      </label>
      <label class="check">
        <input
          type="checkbox"
          name="ping-until-stopped"
          bind:checked={untilStopped}
        />
        <span>Until stopped</span>
      </label>
    {/if}
    {#if running}
      <Button data-probe-stop={kind} onclick={stop}>Stop</Button>
    {:else}
      <Button variant="primary" type="submit" data-probe-start={kind}
        >{kind === "ping" ? "Ping" : "Trace"}{warning ? " anyway" : ""}</Button
      >
    {/if}
  </form>

  {#if run?.warning ?? warning}
    <p class="warning" role="note" data-probe-warning>
      {run?.warning ?? warning}
    </p>
  {/if}

  {#if run}
    <div
      class="results"
      data-probe={kind}
      data-probe-state={running
        ? "running"
        : run.end?.failed
          ? "failed"
          : "done"}
    >
      {#if run.note}<p class="hint">{run.note}</p>{/if}
      <p role="status" class:error={run.end?.failed} data-probe-summary>
        {#if run.end}
          {run.end.summary}
        {:else if run.address === null}
          Looking up the name…
        {:else}
          {kind === "ping" ? "Pinging" : "Tracing the way to"}
          {run.address} from this computer…
        {/if}
      </p>
      {#if run.tally}
        {@const { sent, received, lostPercent, min, average, max } = run.tally}
        <p data-probe-tally>
          {sent} sent, {received} answered, {lostPercent}% lost{#if min !== null && average !== null && max !== null}.
            Fastest {shownMillis(min)}, average {shownMillis(average)}, slowest {shownMillis(
              max,
            )}{/if}
        </p>
      {/if}
      {#if run.pings.length > 0}
        <table>
          <thead>
            <tr><th>Ping</th><th>Answer from</th><th>Time</th><th>TTL</th></tr>
          </thead>
          <tbody>
            <!-- The newest first: it is what one waits for. -->
            {#each [...run.pings].reverse() as { number, answer } (number)}
              <tr data-ping={number} data-answer={answer.kind}>
                <td>{number}</td>
                {#if answer.kind === "silent"}
                  <td colspan="3" class="quiet">No answer</td>
                {:else if answer.kind === "refused"}
                  <td colspan="3" class="quiet"
                    >{answer.from === null
                      ? answer.what
                      : `${answer.from}: ${answer.what}`}</td
                  >
                {:else}
                  <td><code>{answer.from}</code></td>
                  <td>{shownMillis(answer.millis)}</td>
                  <td
                    >{answer.kind === "passed"
                      ? "ran out there"
                      : (answer.ttl ?? "")}</td
                  >
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
      {#if run.hops.length > 0}
        <table>
          <thead>
            <tr>
              <th>Hop</th><th>Answer from</th>
              {#each TRIES as at (at)}<th>Try {at + 1}</th>{/each}
            </tr>
          </thead>
          <tbody>
            {#each run.hops as tries, at (at)}
              {@const from = answerers(tries)}
              <tr data-hop={at + 1}>
                <td>{at + 1}</td>
                <td>
                  {#each from as address (address)}
                    <code>{address}</code>
                  {:else}
                    <span class="quiet">No answer</span>
                  {/each}
                </td>
                {#each TRIES as attempt (attempt)}
                  {@const answer = tries[attempt]}
                  <td>
                    {#if !answer}
                      {running ? "…" : ""}
                    {:else if answer.kind === "silent"}
                      <span class="quiet" title="No answer">*</span>
                    {:else if answer.kind === "refused"}
                      <span class="quiet">{answer.what}</span>
                    {:else}
                      {shownMillis(answer.millis)}
                    {/if}
                  </td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>
  {/if}
</section>

<style>
  section,
  .results {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
  }

  form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    align-items: end;
  }

  label {
    display: grid;
    gap: var(--space-1);
  }

  label > span {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .target input {
    width: 20rem;
    max-width: 100%;
    font-family: var(--font-mono);
  }

  .count {
    width: 5rem;
  }

  .check {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
    min-height: var(--control-height);
  }

  .check > span {
    color: var(--text);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    max-width: 48rem;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .warning {
    padding: var(--space-2) var(--space-3);
    background: var(--warning-bg);
    border: 1px solid var(--warning-border);
    border-radius: var(--radius-md);
  }

  .hint,
  .quiet {
    color: var(--muted);
  }

  .error {
    color: var(--danger);
  }

  table {
    border-collapse: collapse;
    font-variant-numeric: tabular-nums;
  }

  th,
  td {
    padding: var(--space-1) var(--space-4) var(--space-1) 0;
    border-bottom: 1px solid var(--border);
    text-align: left;
    vertical-align: top;
  }

  th {
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  code {
    display: block;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
</style>
