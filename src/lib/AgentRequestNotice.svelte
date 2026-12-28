<script lang="ts">
  // A program outside every job of the app asked the credential agent for
  // a login (#95): the agent answers such a program only for the open
  // workspace, and says so here. Also one that showed a job's token from
  // outside that job: a stolen token, whether it asked for a login, for
  // tunnels or for a session open in the app (#484). A card in the corner that never
  // takes focus, shown until dismissed. What was handed out stays on it
  // until then, however many requests that got nothing follow (an asker
  // cannot push it out); those are counted, the last one named. A job's own processes are not
  // shown: the user started the job. The Logins view lists them all.
  import { onMount } from "svelte";
  import {
    askedFor,
    onAgentRequest,
    outcome,
    programName,
    type AgentRequest,
  } from "./credentials";

  /** How many lines of each kind the card shows. */
  const SHOWN = 4;

  /** What was given to a program outside every job, oldest first. */
  let given = $state<AgentRequest[]>([]);
  /** Tokens shown from outside their job, oldest first. */
  let stolen = $state<AgentRequest[]>([]);
  /** How many others got nothing (refused, or nothing there), and the
   * last of them. */
  let refusals = $state(0);
  let lastRefused = $state<AgentRequest | null>(null);

  const shown = $derived(given.length + stolen.length + refusals);

  onMount(() => {
    const stop = onAgentRequest((request) => {
      if (!request.outside) return;
      if (request.found) given = [...given, request];
      else if (request.job !== null) stolen = [...stolen, request];
      else {
        refusals += 1;
        lastRefused = request;
      }
    });
    return () => void stop.then((unlisten) => unlisten());
  });

  function dismiss() {
    given = [];
    stolen = [];
    refusals = 0;
    lastRefused = null;
  }
</script>

{#if shown > 0}
  <aside class="corner-notice" aria-live="polite" data-agent-notice={shown}>
    <p class="title">A program asked the app for access</p>
    {#each stolen.slice(-SHOWN) as request, index (index)}
      <p class="detail stolen" data-agent-notice-item="stolen">
        <strong>{programName(request)}</strong> showed the token of the job
        {request.job} to ask for {askedFor(request)}: refused. It is not one of
        that job's processes.
      </p>
    {/each}
    {#if stolen.length > SHOWN}
      <p class="detail" data-agent-notice-more="stolen">
        And {stolen.length - SHOWN} more like it.
      </p>
    {/if}
    {#each given.slice(-SHOWN) as request, index (index)}
      <p class="detail" data-agent-notice-item="given">
        <strong>{programName(request)}</strong> asked for {askedFor(request)}:
        given.
      </p>
    {/each}
    {#if given.length > SHOWN}
      <p class="detail" data-agent-notice-more="given">
        And {given.length - SHOWN} more given.
      </p>
    {/if}
    {#if lastRefused}
      <p class="detail" data-agent-notice-item="refused">
        {refusals === 1 ? "One request" : `${refusals} requests`} got nothing, the
        last: <strong>{programName(lastRefused)}</strong> asked for {askedFor(
          lastRefused,
        )} ({outcome(lastRefused)}).
      </p>
    {/if}
    <p class="hint">
      It did not ask as a job of the app. If you do not know it, close it. The
      Logins view lists what was asked lately.
    </p>
    <div class="actions">
      <button
        type="button"
        data-agent-notice-dismiss
        onmousedown={(event) => event.preventDefault()}
        onclick={dismiss}>Dismiss</button
      >
    </div>
  </aside>
{/if}

<style>
  .stolen {
    color: var(--danger);
  }

  .hint {
    color: var(--muted);
  }
</style>
