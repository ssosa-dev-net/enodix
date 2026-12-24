<script lang="ts">
  // What closed with the workspace just left, and why (#518): one of the
  // bottom notices, up until it is dismissed or another workspace opens.
  import X from "@lucide/svelte/icons/x";
  import JobNotice from "./JobNotice.svelte";
  import { leftBehind } from "./leftBehind.svelte";
  import { tellApart } from "./madeFor";

  const names = $derived(
    leftBehind.current
      ? tellApart(leftBehind.current.left, leftBehind.current.opened)
      : null,
  );
</script>

{#if leftBehind.current && names}
  <JobNotice role="status" data-left-behind>
    <span>
      Closed with the workspace {names[0]}: {leftBehind.current.closed.join(
        ", ",
      )}. {leftBehind.current.closed.length === 1 ? "It" : "They"} belonged to
      {names[0]}, whose hosts and logins are not those of {names[1]}. Open {names[0]}
      again to go on there.
    </span>
    <button
      type="button"
      class="compact dismiss"
      data-left-behind-dismiss
      aria-label="Dismiss"
      onclick={() => (leftBehind.current = null)}
      ><X size={14} aria-hidden="true" /></button
    >
  </JobNotice>
{/if}
