<script lang="ts">
  // A secret manager is being asked for the secret of a profile (#177): who
  // is asked and for what, as it may wait for the user (to unlock it, to
  // touch a key), and a way to stop it. One line per lookup, however many
  // logins wait for it. A card in the corner that never takes focus; it
  // shows only once a lookup has taken a moment, so that a manager that
  // answers by itself shows nothing.
  import { onMount } from "svelte";
  import {
    onWaitingLookups,
    stopLookup,
    waitingLookups,
    type WaitingLookup,
  } from "./secretManagers";
  import { visible } from "./visible";

  /** How long a lookup runs before the card shows it, in milliseconds. */
  const SHOWN_AFTER = 700;

  const WHAT = {
    password: "the password",
    passphrase: "the key passphrase",
    enable_secret: "the enable secret",
  } as const;

  let waiting = $state<WaitingLookup[]>([]);
  /** The lookups that have taken long enough to be shown, by id. */
  let slow = $state<number[]>([]);
  const timers = new Map<number, ReturnType<typeof setTimeout>>();

  const shown = $derived(waiting.filter((lookup) => slow.includes(lookup.id)));

  function hear(now: WaitingLookup[]) {
    waiting = now;
    const ids = now.map((lookup) => lookup.id);
    slow = slow.filter((id) => ids.includes(id));
    for (const [id, timer] of timers) {
      if (ids.includes(id)) continue;
      clearTimeout(timer);
      timers.delete(id);
    }
    for (const id of ids) {
      if (timers.has(id)) continue;
      timers.set(
        id,
        setTimeout(() => (slow = [...slow, id]), SHOWN_AFTER),
      );
    }
  }

  onMount(() => {
    // An event always holds the whole list: one that came before the
    // answer is newer than it.
    let heard = false;
    const stop = onWaitingLookups((now) => {
      heard = true;
      hear(now);
    });
    waitingLookups().then(
      (now) => {
        if (!heard && Array.isArray(now)) hear(now);
      },
      () => {},
    );
    return () => {
      for (const timer of timers.values()) clearTimeout(timer);
      void stop.then((unlisten) => unlisten());
    };
  });
</script>

{#if shown.length > 0}
  <aside class="notice" aria-live="polite" data-secret-lookups={shown.length}>
    <p class="title">Waiting for a secret manager</p>
    {#each shown as lookup (lookup.id)}
      <div
        class="lookup"
        data-secret-lookup={lookup.profile}
        data-secret-lookup-started={lookup.started}
      >
        <p>
          <strong>{lookup.title}</strong>
          {lookup.started ? "is asked for" : "will be asked next for"}
          {WHAT[lookup.what]} of the profile {visible(lookup.profile)}.
        </p>
        <button
          type="button"
          data-secret-lookup-stop
          title="The logins that wait for it fail"
          onmousedown={(event) => event.preventDefault()}
          onclick={() => void stopLookup(lookup.id)}>Stop</button
        >
      </div>
    {/each}
    <p class="hint">
      If it asks you to unlock it, to approve this or to touch a key, do so
      there. The logins that need it go on by themselves.
    </p>
  </aside>
{/if}

<style>
  .notice {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .lookup {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: start;
    gap: var(--space-2);
  }

  .hint {
    color: var(--muted);
  }
</style>
