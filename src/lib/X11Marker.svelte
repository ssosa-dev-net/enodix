<script lang="ts">
  // The session header's marker while the device's programs may show their
  // windows here (#687), and the button that ends it.
  import { onMount } from "svelte";
  import { onX11Changed, stopX11, x11Of, type X11Kind } from "./session";

  interface Props {
    /** A connected session. */
    sessionId: number;
    /** It is stopped, and the button that had the focus goes. */
    onstopped?: () => void;
  }

  let { sessionId, onstopped }: Props = $props();

  let kind = $state<X11Kind | null>(null);
  let error = $state<string | null>(null);
  let asked = 0;

  async function read() {
    const turn = ++asked;
    const now = await x11Of(sessionId).catch(() => null);
    if (turn === asked) kind = now;
  }

  onMount(() => {
    let gone = false;
    let unlisten = () => {};
    // Listening first: a change while it reads is read again.
    void onX11Changed(() => void read()).then((stop) => {
      if (gone) stop();
      else unlisten = stop;
      void read();
    });
    return () => {
      gone = true;
      asked++;
      unlisten();
    };
  });

  async function stop() {
    error = null;
    try {
      await stopX11(sessionId);
      onstopped?.();
    } catch (reason) {
      error = `Cannot stop it: ${reason}`;
    }
  }

  const title = $derived(
    kind === "full"
      ? "Programs on this device can show windows here and have full access to your X display: they can watch it and type into its windows"
      : "Programs on this device can show windows here, limited: they can read what you copy and take over the keyboard, but not see into your other windows",
  );
</script>

{#if kind}
  <span
    class="marker"
    class:full={kind === "full"}
    data-x11-forwarded={kind}
    {title}
  >
    {kind === "full" ? "X11 full" : "X11"}
    <button
      data-x11-stop
      title="Close the windows of this device's programs and show no more in this tab"
      aria-label="Stop X11 forwarding"
      onclick={stop}>Stop</button
    >
    {#if error}<span role="alert">{error}</span>{/if}
  </span>
{/if}

<style>
  .marker {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding: 0 var(--space-1-5);
    line-height: 18px;
    color: var(--warning);
    border: 1px solid currentColor;
    border-radius: var(--radius-full);
  }

  .marker.full {
    color: var(--danger);
  }

  /* No taller than the text beside it: the header is one low line. */
  button {
    height: 18px;
    min-height: 0;
    padding: 0 var(--space-1);
    border: none;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    line-height: inherit;
    cursor: pointer;
  }

  button:hover {
    background: var(--selected);
  }
</style>
