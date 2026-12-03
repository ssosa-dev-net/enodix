<script lang="ts">
  // The TFTP server in the status line (#137): there for as long as it
  // listens, in every window, with its address, the time it has left and
  // a Stop button.
  import Server from "@lucide/svelte/icons/server";
  import {
    followTftp,
    listening,
    stopTftp,
    tftp,
    timeLeft,
  } from "./tftp.svelte";

  interface Props {
    /** Opens the TFTP panel; without it the item only shows. */
    onopen?: () => void;
  }

  let { onopen }: Props = $props();

  let now = $state(Date.now());
  let stopping = $state(false);

  $effect(() => {
    void followTftp();
    const timer = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(timer);
  });

  const status = $derived(listening(tftp.status) ? tftp.status : null);

  async function stop() {
    stopping = true;
    try {
      await stopTftp();
    } finally {
      stopping = false;
    }
  }
</script>

{#if status}
  {@const title = `TFTP server on ${status.address}, serving ${status.folder}${status.allowWrite ? " (uploads allowed)" : " (read only)"}; stops by itself in ${timeLeft(status, now)}`}
  {#if onopen}
    <button
      type="button"
      class="item tftp"
      data-status-tftp={status.address}
      {title}
      onclick={onopen}
    >
      <Server size={12} aria-hidden="true" />
      TFTP {status.address} · {timeLeft(status, now)}
    </button>
  {:else}
    <span class="item tftp" data-status-tftp={status.address} {title}>
      <Server size={12} aria-hidden="true" />
      TFTP {status.address} · {timeLeft(status, now)}
    </span>
  {/if}
  <button
    type="button"
    class="action"
    data-tftp-stop
    title="Stop the TFTP server: its port closes, transfers going on end"
    disabled={stopping}
    onclick={stop}>Stop</button
  >
{/if}

<style>
  .item {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .tftp {
    color: var(--warning);
  }

  button.item {
    height: 18px;
    padding: 0 var(--space-1);
    border: none;
    background: none;
    font: inherit;
    cursor: pointer;
  }

  button.item:hover {
    text-decoration: underline;
  }

  .action {
    height: 18px;
    padding: 0 var(--space-2);
    font-size: var(--text-2xs);
  }
</style>
