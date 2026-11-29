<script lang="ts">
  // The answers the user gave to programs outside every job that still
  // hold (#95): each for one running program, until it ends. **Take back**
  // forgets one, and that program is asked again. In the Credentials view.
  import { onMount } from "svelte";
  import {
    agentDecisions,
    forgetAgentDecision,
    onAgentRequest,
    type AgentDecision,
  } from "./credentials";
  import { visible } from "./visible";

  let decisions = $state<AgentDecision[]>([]);

  function reload() {
    agentDecisions().then(
      (held) => (decisions = held),
      () => {},
    );
  }

  onMount(() => {
    reload();
    // A new answer shows with the request it let through.
    const stop = onAgentRequest(reload);
    return () => void stop.then((unlisten) => unlisten());
  });

  async function takeBack(decision: AgentDecision) {
    decisions = decisions.filter((each) => each.id !== decision.id);
    try {
      await forgetAgentDecision(decision.id);
    } finally {
      reload();
    }
  }
</script>

{#if decisions.length > 0}
  <p class="note">Your answers that hold, each until its program ends:</p>
  <ul data-agent-decisions>
    {#each decisions as decision (decision.id)}
      <li data-agent-decision={decision.id}>
        <span class="text">
          <strong dir="ltr" class="program"
            >{visible(
              decision.program.split(/[\\/]/).pop() || decision.program,
            )}</strong
          >
          <small
            >{decision.allowed ? "allowed" : "refused"}, process {decision.process}</small
          >
        </span>
        <button
          type="button"
          data-agent-decision-forget
          onclick={() => takeBack(decision)}>Take back</button
        >
      </li>
    {/each}
  </ul>
{/if}

<style>
  .note {
    margin: var(--space-1) var(--space-2);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-2) var(--space-1) var(--space-3);
  }

  .text {
    flex: 1;
    min-width: 0;
    display: grid;
  }

  .program {
    unicode-bidi: isolate;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: var(--weight-medium);
  }

  small {
    color: var(--muted);
    font-size: var(--text-2xs);
  }

  button {
    flex: none;
    font-size: var(--text-xs);
  }
</style>
