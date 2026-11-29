<script lang="ts">
  // The yeses the user gave to programs outside every job that still hold
  // (#95): each handed its program a key that answers it with no question,
  // in its workspace, until taken back, the app closes, or its time is up.
  // **Take back** makes that key worth nothing: the program is asked again.
  // In the Credentials view.
  import { onMount } from "svelte";
  import {
    agentDecisions,
    forgetAgentDecision,
    onAgentRequest,
    type AgentDecision,
  } from "./credentials";
  import { visible } from "./visible";

  let decisions = $state<AgentDecision[]>([]);

  /** When the yes stops holding, as the user's clock says. */
  function until(decision: AgentDecision): string {
    return new Date(decision.untilMs).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
    });
  }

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
  <p class="note">
    Programs you allowed, each until you take it back, the app closes, or the
    time shown:
  </p>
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
            >{decision.process === null
              ? "allowed"
              : `allowed, process ${decision.process}`}{decision.caller &&
            decision.caller !== decision.program
              ? `, started by ${visible(decision.caller.split(/[\\/]/).pop() || decision.caller)}`
              : ""}, until {until(decision)}</small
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
