<script lang="ts">
  // Stored logins of the open workspace that wait for the user's yes
  // (#343): hosts this computer has not seen (a pull added them, a new
  // workspace with a known identifier), moved hosts, another profile,
  // another way, TLS turned off. Grouped by profile, one yes per profile,
  // so a pull that adds a hundred hosts is answered in a few clicks; each
  // yes keeps only what it listed. A card in the corner that never takes
  // focus and never blocks the window; connecting to one host still asks
  // in its pane, and jobs leave such hosts out until the yes.
  import {
    acceptLogins,
    addressChangeText,
    loginsWaiting,
    type AddressChange,
  } from "./credentials";
  import { profiles } from "./profiles.svelte";
  import { visible } from "./visible";

  let {
    root,
    revision,
  }: {
    /** The open workspace's folder; null: none is open. */
    root: string | null;
    /** Its revision: a reload may have added or changed hosts. */
    revision: number | null;
  } = $props();

  let waiting = $state<AddressChange[]>([]);
  /** The logins the user said "not now" to, by `key`, per folder: the
   * card comes back only for one not among them. */
  let dismissed = $state<Set<string>>(new Set());
  /** The lists are shown: folded, the card is one line. */
  let open = $state(false);
  let message = $state("");
  let busy = $state(false);

  // Answers can arrive out of order; only the latest request's counts.
  let latest = 0;

  async function refresh() {
    const ticket = ++latest;
    try {
      const found = await loginsWaiting();
      if (ticket === latest) waiting = Array.isArray(found) ? found : [];
    } catch {
      if (ticket === latest) waiting = [];
    }
  }

  $effect(() => {
    void revision;
    // A profile set up, changed or the vault unlocked changes what waits.
    void profiles.view;
    void profiles.vault;
    if (root === null) {
      waiting = [];
      return;
    }
    void refresh();
  });

  const key = (change: AddressChange) =>
    `${change.host}\n${change.way ?? "ssh"}\n${change.profile}`;
  const kept = (change: AddressChange) => `${root}\n${key(change)}`;

  const groups = $derived.by(() => {
    const byProfile = new Map<string, AddressChange[]>();
    for (const change of waiting) {
      const group = byProfile.get(change.profile) ?? [];
      group.push(change);
      byProfile.set(change.profile, group);
    }
    return [...byProfile].map(([profile, changes]) => ({ profile, changes }));
  });

  const asked = $derived(
    waiting.some((change) => !dismissed.has(kept(change))),
  );

  function notNow() {
    dismissed = new Set([...dismissed, ...waiting.map(kept)]);
    open = false;
  }

  async function accept(changes: AddressChange[]) {
    busy = true;
    try {
      await acceptLogins(changes);
      message = "";
    } catch (error) {
      message = String(error);
    } finally {
      busy = false;
    }
    await refresh();
    // What is left folds back to one line.
    open = false;
  }

  const hosts = (count: number) => (count === 1 ? "1 host" : `${count} hosts`);
</script>

{#if asked}
  <aside class="notice" aria-live="polite" data-logins-waiting>
    <p class="title">
      {waiting.length === 1
        ? "1 stored login waits"
        : `${waiting.length} stored logins wait`} for your yes
    </p>
    <div class="actions">
      <button
        type="button"
        data-logins-waiting-action="dismiss"
        onmousedown={(event) => event.preventDefault()}
        onclick={notNow}>Not now</button
      >
      <button
        type="button"
        data-logins-waiting-action="review"
        aria-expanded={open}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (open = !open)}>{open ? "Hide" : "Review"}</button
      >
    </div>
    {#if open}
      <p class="detail">
        They would go where they have not gone from this computer. Until you say
        yes, connecting asks first and jobs leave these hosts out.
      </p>
      {#each groups as group (group.profile)}
        <section data-logins-waiting-profile={group.profile}>
          <!-- Folded, so the card stays small beside the panes' questions;
             the yes sends only what the list holds. -->
          <details>
            <summary class="profile">
              The profile <code>{visible(group.profile)}</code>, {hosts(
                group.changes.length,
              )}
            </summary>
            <ul>
              {#each group.changes as change (key(change))}
                <li data-logins-waiting-change={change.host}>
                  {visible(addressChangeText(change))}
                </li>
              {/each}
            </ul>
          </details>
          <div class="actions">
            <button
              type="button"
              data-logins-waiting-accept={group.profile}
              disabled={busy}
              onmousedown={(event) => event.preventDefault()}
              onclick={() => accept(group.changes)}
              >Send it to {hosts(group.changes.length)}</button
            >
          </div>
        </section>
      {/each}
    {/if}
    {#if message}<p class="detail" data-logins-waiting-message>
        {message}
      </p>{/if}
  </aside>
{/if}

<style>
  .notice {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-3) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  section {
    display: grid;
    gap: var(--space-1);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title,
  .profile {
    font-weight: var(--weight-semibold);
  }

  .profile {
    cursor: pointer;
    overflow-wrap: anywhere;
  }

  .detail {
    color: var(--muted);
  }

  ul {
    margin: 0;
    padding-left: var(--space-4);
    max-height: calc(var(--space-6) * 5);
    overflow-y: auto;
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  code {
    font-family: var(--font-mono);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
