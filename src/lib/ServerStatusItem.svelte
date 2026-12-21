<script lang="ts">
  // A temporary server in the status line (#137), TFTP, SFTP or FTP: there for
  // as long as it listens, in every window, with its address, the time it
  // has left and a Stop button. Its markers are named after the server:
  // `data-status-tftp` and `data-tftp-stop`, `data-status-sftp` and
  // `data-sftp-stop`.
  import Server from "@lucide/svelte/icons/server";
  import { timeLeft, type ServerMarker } from "./serve";

  interface Props {
    /** The marker's name. */
    marker: ServerMarker;
    /** The server's name in words: `TFTP`, `SFTP`, `FTP`. */
    name: string;
    /** The server while it listens; null: nothing shown. */
    status: {
      address: string;
      folder: string;
      allowWrite: boolean;
      stopsAt: number;
    } | null;
    /** Follows the server (once per window). */
    follow: () => unknown;
    onstop: () => Promise<void>;
    /** Opens the server's panel; without it the item only shows. */
    onopen?: () => void;
  }

  let { marker, name, status, follow, onstop, onopen }: Props = $props();

  let now = $state(Date.now());
  let stopping = $state(false);

  $effect(() => {
    void follow();
    const timer = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(timer);
  });

  async function stop() {
    stopping = true;
    try {
      await onstop();
    } finally {
      stopping = false;
    }
  }
</script>

{#if status}
  {@const title = `${name} server on ${status.address}, serving ${status.folder}${status.allowWrite ? " (uploads allowed)" : " (read only)"}; stops by itself in ${timeLeft(status, now)}`}
  {@const item = { [`data-status-${marker}`]: status.address }}
  {#if onopen}
    <button
      type="button"
      class="item server"
      {...item}
      {title}
      onclick={onopen}
    >
      <Server size={12} aria-hidden="true" />
      {`${name} ${status.address} · ${timeLeft(status, now)}`}
    </button>
  {:else}
    <span class="item server" {...item} {title}>
      <Server size={12} aria-hidden="true" />
      {`${name} ${status.address} · ${timeLeft(status, now)}`}
    </span>
  {/if}
  <button
    type="button"
    class="action"
    {...{ [`data-${marker}-stop`]: "" }}
    title={`Stop the ${name} server: its port closes, transfers going on end`}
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

  .server {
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
