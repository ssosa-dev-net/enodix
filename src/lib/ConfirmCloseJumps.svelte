<script lang="ts">
  // "Close shared connections" (#125): what goes over them is said first,
  // from the core's own count. Shown while `closingJumps.asked` holds that
  // count, in the window that asked.
  import { onDestroy, tick } from "svelte";
  import {
    closeSharedJumps,
    closingJumps,
    jumpText,
    sharedJumps,
    type SharedJumpsInUse,
  } from "./jumps.svelte";

  interface Props {
    /** The dialog is gone: the terminal takes the keys again. */
    ondone: () => void;
  }

  let { ondone }: Props = $props();

  let cancel = $state<HTMLButtonElement>();
  let failure = $state<string | null>(null);

  const asked = $derived(closingJumps.asked);

  // Taken from the terminal; Enter by reflex closes nothing.
  $effect(() => {
    if (asked) void tick().then(() => cancel?.focus());
  });

  onDestroy(() => (closingJumps.asked = null));

  function done() {
    closingJumps.asked = null;
    failure = null;
    ondone();
  }

  async function close() {
    try {
      await closeSharedJumps();
    } catch (error) {
      failure = `They could not be closed: ${error}`;
      return;
    }
    done();
  }

  function onkeydown(event: KeyboardEvent) {
    if (!asked || event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    done();
  }

  const number = (count: number, one: string, more: string) =>
    `${count} ${count === 1 ? one : more}`;

  /** What ends with them, in words; empty: nothing goes over them. */
  function ends(use: SharedJumpsInUse): string[] {
    return [
      ...(use.sessions > 0
        ? [
            `${number(use.sessions, "tab or tunnel goes", "tabs and tunnels go")} over ${use.connections === 1 ? "it" : "them"} and will be disconnected.`,
          ]
        : []),
      ...(use.jobs > 0
        ? [
            `${number(use.jobs, "running job uses", "running jobs use")} ${use.connections === 1 ? "it" : "them"}: the hosts it is on and those it has not reached yet behind ${use.connections === 1 ? "that jump host" : "those jump hosts"} fail. What was sent to a device stays done.`,
          ]
        : []),
    ];
  }
</script>

<svelte:window {onkeydown} />

{#if asked}
  <div
    class="backdrop"
    role="dialog"
    aria-modal="true"
    aria-labelledby="close-jumps-title"
    data-confirm-close-jumps
  >
    <div class="card">
      <h2 id="close-jumps-title">
        {asked.connections === 0
          ? "No connection to a jump host is shared now"
          : `Close ${number(asked.connections, "shared connection", "shared connections")}?`}
      </h2>
      {#if asked.connections > 0}
        <ul>
          {#each sharedJumps.list as jump (jump.id)}
            <li data-shared-jump={jump.jumpHost}>{jumpText(jump)}</li>
          {/each}
        </ul>
        {#each ends(asked) as line (line)}
          <p data-close-jumps-ends>{line}</p>
        {:else}
          <p>
            Nothing goes over {asked.connections === 1 ? "it" : "them"} now.
          </p>
        {/each}
        <p>The next tab through a jump host logs in to it again.</p>
      {/if}
      {#if failure}
        <p class="error" role="alert">{failure}</p>
      {/if}
      <div class="actions">
        <button
          type="button"
          data-close-jumps="cancel"
          bind:this={cancel}
          onclick={done}>{asked.connections === 0 ? "OK" : "Cancel"}</button
        >
        {#if asked.connections > 0}
          <button type="button" data-close-jumps="close" onclick={close}
            >{asked.connections === 1 ? "Close it" : "Close them"}</button
          >
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 24;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
  }

  .card {
    width: min(28rem, 100%);
    max-height: 100%;
    overflow: auto;
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  ul {
    margin: 0;
    padding-left: var(--space-4);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .error {
    color: var(--danger);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
