<script lang="ts">
  // Stored logins of the open workspace that wait for the user's yes
  // (#343): hosts this computer has not seen (a pull added them, a new
  // workspace with a known identifier), moved hosts, another profile,
  // another way, TLS turned off. Grouped by profile, one yes per profile,
  // so a pull that adds a hundred hosts is answered in a few clicks; each
  // yes sends only the list as it was when the user opened it (a login that
  // arrives later is not taken with it). A card in the corner that never takes
  // focus and never blocks the window; connecting to one host still asks
  // in its pane, and jobs leave such hosts out until the yes.
  import type { WorkspaceRoot } from "./madeFor";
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
    root: WorkspaceRoot | null;
    /** Its revision: a reload may have added or changed hosts. */
    revision: number | null;
  } = $props();

  let waiting = $state<AddressChange[]>([]);
  /** The logins the user said "not now" to, by `key`, per folder: the
   * card comes back only for one not among them. */
  let dismissed = $state<Set<string>>(new Set());
  /** The lists are shown: folded, the card is one line. */
  let open = $state(false);
  /** Each opened group's list as it was when opened, by group key: what it
   * shows and what its yes sends. A group not opened sends nothing. */
  let opened = $state<Record<string, AddressChange[]>>({});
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

  // Another workspace opened: the lists opened here are the other one's, and
  // their yes with them (#518).
  let listed: string | null | undefined = undefined;
  $effect.pre(() => {
    if (root === listed) return;
    listed = root;
    waiting = [];
    message = "";
    fold();
  });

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

  type Group = {
    key: string;
    profile: string;
    proxy: boolean;
    changes: AddressChange[];
  };

  // By profile as the core finds profiles (case aside); a proxy login's
  // named secret apart from a profile of the same name.
  const groups = $derived.by(() => {
    const byKey = new Map<string, Group>();
    for (const change of waiting) {
      const proxy = change.way === "proxy";
      const groupKey = `${proxy ? "proxy" : "profile"}\n${change.profile.trim().toLowerCase()}`;
      const group = byKey.get(groupKey) ?? {
        key: groupKey,
        profile: change.profile,
        proxy,
        changes: [],
      };
      group.changes.push(change);
      byKey.set(groupKey, group);
    }
    return [...byKey.values()];
  });

  /** What `group` shows: its list as opened, else as it is now. */
  const shown = (group: Group) => opened[group.key] ?? group.changes;

  function toggled(group: Group, isOpen: boolean) {
    if (isOpen) {
      // The list as it was when opened; a late toggle never replaces it.
      if (opened[group.key]) return;
      opened = { ...opened, [group.key]: $state.snapshot(group.changes) };
    } else {
      const { [group.key]: _, ...rest } = opened;
      opened = rest;
    }
  }

  function fold() {
    open = false;
    opened = {};
  }

  const asked = $derived(
    waiting.some((change) => !dismissed.has(kept(change))),
  );

  function notNow() {
    dismissed = new Set([...dismissed, ...waiting.map(kept)]);
    fold();
  }

  async function accept(changes: AddressChange[]) {
    if (root === null) return;
    busy = true;
    try {
      await acceptLogins(root, changes);
      message = "";
    } catch (error) {
      message = String(error);
    } finally {
      busy = false;
    }
    await refresh();
    // What is left folds back to one line.
    fold();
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
        onclick={() => (open ? fold() : (open = true))}
        >{open ? "Hide" : "Review"}</button
      >
    </div>
    {#if open}
      <p class="detail">
        They would go where they have not gone from this computer. Until you say
        yes, connecting asks first and jobs leave these hosts out.
      </p>
      {#each groups as group (group.key)}
        {@const list = shown(group)}
        <section data-logins-waiting-profile={group.profile}>
          <!-- Folded, so the card stays small beside the panes' questions;
             the yes is offered once the list is open, and sends that list. -->
          <details
            ontoggle={(event) => toggled(group, event.currentTarget.open)}
          >
            <summary class="profile">
              {group.proxy ? "The proxy login" : "The profile"}
              <code>{visible(group.profile)}</code>, {hosts(list.length)}
            </summary>
            <ul>
              {#each list as change (key(change))}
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
              disabled={busy || !opened[group.key]}
              title={opened[group.key] ? undefined : "Open the list first"}
              onmousedown={(event) => event.preventDefault()}
              onclick={() => {
                const sent = opened[group.key];
                if (sent) void accept(sent);
              }}>Send it to {hosts(list.length)}</button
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
