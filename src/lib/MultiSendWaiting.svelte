<script lang="ts">
  // The session header's note while it waits for the next line of the
  // multi-send group (#118).
  import { onMount } from "svelte";
  import { followMultiSend, waitsForLine } from "./multiSend.svelte";

  interface Props {
    /** The session shown; `null` until it is open. */
    sessionId: number | null;
  }

  let { sessionId }: Props = $props();

  onMount(() => {
    void followMultiSend();
  });
</script>

{#if waitsForLine(sessionId)}
  <span
    class="waiting"
    data-waiting-for-line
    title="This session joined while a line was being typed. It receives nothing until the next line starts (after Enter, or a pause), so that it never gets half a command."
    >· waiting for the next line</span
  >
{/if}

<style>
  .waiting {
    color: var(--warning);
  }
</style>
