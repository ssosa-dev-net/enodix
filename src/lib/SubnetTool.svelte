<script lang="ts">
  // The subnet calculator in the Network tools tab (#685): works as one
  // types. The arithmetic is the core's.
  import CopyButton from "./CopyButton.svelte";
  import {
    describeSubnet,
    splitSubnet,
    type Split,
    type Subnet,
  } from "./probes.svelte";

  interface Props {
    /** The tab's host's address, to start from; "" for none. */
    address: string;
  }

  let { address }: Props = $props();

  let typed = $state<string | null>(null);
  const text = $derived(typed ?? address);
  let subnet = $state<Subnet | null>(null);
  /** What to type, or what is wrong with what is typed. */
  let hint = $state<string | null>(null);
  let size = $state<number | null>(null);
  let split = $state<Split | null>(null);
  let splitHint = $state<string | null>(null);

  $effect(() => {
    let stale = false;
    describeSubnet(text).then(
      (found) => {
        if (stale) return;
        subnet = found;
        hint = null;
      },
      (reason) => {
        if (stale) return;
        subnet = null;
        hint = String(reason);
      },
    );
    return () => {
      stale = true;
    };
  });

  $effect(() => {
    if (!subnet || size === null) {
      split = null;
      splitHint = null;
      return;
    }
    if (!Number.isInteger(size) || size < 0) {
      split = null;
      splitHint = "A prefix length is a whole number.";
      return;
    }
    let stale = false;
    splitSubnet(subnet.cidr, size).then(
      (found) => {
        if (stale) return;
        split = found;
        splitHint = null;
      },
      (reason) => {
        if (stale) return;
        split = null;
        splitHint = String(reason);
      },
    );
    return () => {
      stale = true;
    };
  });

  /** A number in digits, in groups of three. */
  const grouped = (digits: string) =>
    digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");

  const rows = $derived<[string, string, string | null][]>(
    subnet
      ? [
          ["cidr", "Network", subnet.cidr],
          ["mask", "Mask", subnet.mask],
          ["wildcard", "Wildcard mask", subnet.wildcard],
          ["first", "First address", subnet.first],
          ["last", "Last address", subnet.last],
          ["broadcast", "Broadcast", subnet.broadcast],
          ["usable", "Addresses for devices", grouped(subnet.usable)],
          ["purpose", "Set aside for", subnet.purpose],
        ]
      : [],
  );
</script>

<section>
  <label>
    <span>Network, or an address with its prefix or mask</span>
    <input
      name="subnet"
      spellcheck="false"
      autocomplete="off"
      placeholder="10.1.2.0/24, 10.1.2.3 255.255.255.0 or 2001:db8::/48"
      bind:value={() => text, (value) => (typed = value)}
    />
  </label>
  {#if hint}<p class="hint" role="status" data-subnet-hint>{hint}</p>{/if}
  {#if subnet}
    <dl data-subnet={subnet.cidr}>
      {#each rows as [key, label, value] (key)}
        {#if value !== null}
          <dt>{label}</dt>
          <dd data-subnet-row={key}>
            <span>{value}</span>
            {#if key !== "usable" && key !== "purpose"}
              <CopyButton {value} what={label.toLowerCase()} compact />
            {/if}
          </dd>
        {/if}
      {/each}
    </dl>
    <label>
      <span>Split into networks of this prefix length</span>
      <input
        class="size"
        name="subnet-split"
        type="number"
        min={subnet.prefix}
        max={subnet.version === 4 ? 32 : 128}
        placeholder={`/${Math.min(subnet.prefix + 1, subnet.version === 4 ? 32 : 128)}`}
        bind:value={size}
      />
    </label>
    {#if splitHint}<p class="hint" role="status">{splitHint}</p>{/if}
    {#if split}
      <p data-subnet-count={split.count}>
        {grouped(split.count)}
        {split.count === "1" ? "network" : "networks"}{split.more
          ? `, the first ${split.networks.length} shown`
          : ""}
      </p>
      <table>
        <thead>
          <tr>
            <th>Network</th><th>First address</th><th>Last address</th>
            {#if split.networks[0]?.broadcast}<th>Broadcast</th>{/if}
          </tr>
        </thead>
        <tbody>
          {#each split.networks as part (part.cidr)}
            <tr data-subnet-part={part.cidr}>
              <td>{part.cidr}</td><td>{part.first}</td><td>{part.last}</td>
              {#if part.broadcast}<td>{part.broadcast}</td>{/if}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  {/if}
</section>

<style>
  section {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
  }

  label {
    display: grid;
    gap: var(--space-1);
    max-width: 100%;
  }

  label > span,
  .hint,
  dt {
    color: var(--muted);
  }

  label > span {
    font-size: var(--text-xs);
  }

  input {
    width: 28rem;
    max-width: 100%;
    font-family: var(--font-mono);
  }

  .size {
    width: 6rem;
  }

  p {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-0-5) var(--space-4);
    align-items: center;
    margin: 0;
  }

  dd {
    display: flex;
    gap: var(--space-1);
    align-items: center;
    min-height: var(--control-height-small);
    margin: 0;
    overflow-wrap: anywhere;
  }

  dd > span,
  td {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  table {
    border-collapse: collapse;
  }

  th,
  td {
    padding: var(--space-1) var(--space-4) var(--space-1) 0;
    border-bottom: 1px solid var(--border);
    text-align: left;
  }

  th {
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
</style>
