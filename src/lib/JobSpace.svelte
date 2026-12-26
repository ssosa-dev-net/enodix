<script lang="ts">
  // What the check of the devices' free space says in a file job's
  // pre-flight (#686): how far it is, and, when a device has too little room
  // or cannot say, the choice what to do. Nothing has been sent by then.
  import { spaceText, type ShownPlan } from "./jobs";
  import { fits, type SpaceCheck } from "./spaceCheck.svelte";
  import { visible } from "./visible";

  interface Props {
    plan: ShownPlan;
    check: SpaceCheck;
  }

  let { plan, check }: Props = $props();

  const counts = $derived.by(() => {
    const count = { fits: 0, short: 0, unknown: 0, unreached: 0 };
    for (const host of plan.hosts) {
      const space = check.hosts[host.id];
      if (fits(space)) count.fits += 1;
      else if (space?.kind === "short") count.short += 1;
      else if (space?.kind === "unknown") count.unknown += 1;
      else if (space && !["waiting", "checking"].includes(space.kind))
        count.unreached += 1;
    }
    return count;
  });
  const answered = $derived(
    counts.fits + counts.short + counts.unknown + counts.unreached,
  );
  /** The hosts to read about: those the file is not known to fit on. */
  const doubtful = $derived(
    plan.hosts.filter((host) => {
      const space = check.hosts[host.id];
      return space && !fits(space);
    }),
  );
  const devices = (count: number) =>
    count === 1 ? "1 device" : `${count} devices`;
</script>

{#if check.running}
  <p class="space" role="status" data-job-space="running">
    Asking the devices for their free space: {answered} of {plan.hosts.length}
    answered. Nothing is sent yet.
  </p>
  {#each plan.hosts.filter((host) => check.waits[host.id]) as host (host.id)}
    <p class="space" role="status" data-job-space-waits={host.id}>
      <strong>{visible(host.name)}</strong>: {visible(check.waits[host.id])}
    </p>
  {/each}
{:else if check.done}
  <div class="space" role="alert" data-job-space="decide">
    <p>
      Nothing was sent yet.
      {#if counts.short > 0}
        The file does not fit on {devices(counts.short)}.
      {/if}
      {#if counts.unknown > 0}
        {devices(counts.unknown)} did not say how much room there is.
      {/if}
      {#if counts.unreached > 0}
        {devices(counts.unreached)} could not be asked.
      {/if}
      {#if counts.fits > 0}
        It fits on {devices(counts.fits)}.
      {/if}
    </p>
    <ul>
      {#each doubtful as host (host.id)}
        <li
          data-job-space-host={host.id}
          data-space={check.hosts[host.id].kind}
        >
          <strong>{visible(host.name)}</strong>: {visible(
            spaceText(check.hosts[host.id]),
          )}
        </li>
      {/each}
    </ul>
  </div>
{/if}

<style>
  .space {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  div.space {
    flex: none;
    max-height: 12rem;
    overflow-y: auto;
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  p {
    margin: 0;
  }

  ul {
    margin: var(--space-1) 0 0;
    padding-left: var(--space-4);
  }
</style>
