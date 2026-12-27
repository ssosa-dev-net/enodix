<script lang="ts">
  // The status line's multi-send item (#117): "Multi-send: n sessions, m
  // production" in every window while a group exists, whichever window each
  // member is in, and the list it opens: every member by name with its
  // state, Leave for each, and End group.
  import { untrack } from "svelte";
  import Button from "./Button.svelte";
  import { groupView } from "./groupState.svelte";
  import { groupOverview, type GroupLink, type LayoutEdit } from "./layout";
  import { onWorkspaceChanged } from "./workspace";

  interface Props {
    /** How many members the group has, and its revision: the page asks the
     * shell for the list again whenever the revision moves. */
    groupSize: number;
    groupRevision: number;
    /** Sends the edit: a member leaves, or the group ends. */
    onedit: (edit: LayoutEdit) => void;
  }

  let { groupSize, groupRevision, onedit }: Props = $props();

  /** How often the list is read again while it is open: a member's
   * state and a host marked production change without the group moving. */
  const REFRESH_MS = 1000;

  const overview = $derived(groupView.overview);
  let open = $state(false);
  let panel = $state<HTMLElement | null>(null);
  let button = $state<HTMLButtonElement | null>(null);
  /** Only the latest answer counts. */
  let asked = 0;

  async function refresh() {
    const mine = ++asked;
    try {
      const read = await groupOverview();
      if (mine === asked) groupView.overview = read;
    } catch {
      // The status line has nothing to say about a list it cannot read.
    }
  }

  $effect(() => {
    // The group's size and revision are what this window is told.
    void groupRevision;
    if (groupSize > 0) {
      void refresh();
    } else {
      asked++;
      groupView.overview = null;
      open = false;
    }
  });

  // A host marked production (or no longer) while the group stands: the
  // count must not say 0 while a production device is in it.
  $effect(() => {
    let off: (() => void) | undefined;
    let gone = false;
    void onWorkspaceChanged(() => {
      if (untrack(() => groupSize) > 0) void refresh();
    }).then((unlisten) => {
      if (gone) unlisten();
      else off = unlisten;
    });
    return () => {
      gone = true;
      off?.();
    };
  });

  $effect(() => {
    if (!open) return;
    const timer = setInterval(() => void refresh(), REFRESH_MS);
    return () => clearInterval(timer);
  });

  const LINK_TEXT: Record<GroupLink, string> = {
    connecting: "Connecting: keys do not reach it yet",
    connected: "Connected",
    closed: "Disconnected: keys do not reach it",
  };

  const text = $derived(
    overview
      ? `Multi-send: ${overview.sessions} ${overview.sessions === 1 ? "session" : "sessions"}, ${overview.production} production`
      : "",
  );

  function onpointerdown(event: PointerEvent) {
    if (!open) return;
    const target = event.target as Node;
    if (panel?.contains(target) || button?.contains(target)) return;
    open = false;
  }

  function onkeydown(event: KeyboardEvent) {
    if (open && event.key === "Escape") {
      open = false;
      button?.focus();
    }
  }
</script>

<svelte:window {onpointerdown} {onkeydown} />

{#if overview}
  <span class="holder">
    <button
      class="item"
      class:production={overview.production > 0}
      type="button"
      data-status-group
      data-group-sessions={overview.sessions}
      data-group-production={overview.production}
      title="Everything typed in a member reaches every connected member, in any window. Click for the list."
      aria-haspopup="dialog"
      aria-expanded={open}
      bind:this={button}
      onclick={() => {
        open = !open;
        if (open) void refresh();
      }}
    >
      {text}
    </button>
    {#if open}
      <div
        class="panel"
        role="dialog"
        aria-label="Multi-send group"
        data-group-list
        bind:this={panel}
      >
        <h3>Multi-send group</h3>
        <p class="note">
          Keys typed in any member reach every connected member, in any window.
        </p>
        <ul>
          {#each overview.members as member (`${member.window}/${member.tab}`)}
            <li
              data-group-member={member.name}
              data-group-link={member.link}
              data-group-member-production={member.production}
            >
              <span class="name">{member.name || "A new tab"}</span>
              {#if member.production}
                <span class="badge" data-group-member-badge>Production</span>
              {:else}
                <span></span>
              {/if}
              <span class="state" class:bad={member.link !== "connected"}
                >{LINK_TEXT[member.link]}</span
              >
              <Button
                size="compact"
                data-group-leave
                onclick={() =>
                  onedit({
                    kind: "leaveMember",
                    window: member.window,
                    tab: member.tab,
                  })}>Leave</Button
              >
            </li>
          {/each}
        </ul>
        <div class="actions">
          <Button
            size="compact"
            data-group-end
            onclick={() => {
              onedit({ kind: "endGroup" });
              open = false;
            }}>End group</Button
          >
        </div>
      </div>
    {/if}
  </span>
{/if}

<style>
  .holder {
    position: relative;
    flex: none;
  }

  .item {
    min-height: 0;
    padding: 0 var(--space-1-5);
    font: inherit;
    line-height: 14px;
    color: var(--multi-send-text);
    background: var(--multi-send-bg);
    border: 1px solid var(--multi-send);
    border-radius: var(--radius-full);
    cursor: pointer;
  }

  /* A production device in the group: the same item, in the production
     colours, so that it is read before a key is typed. */
  .item.production {
    color: var(--on-env-production);
    background: var(--env-production);
    border-color: var(--env-production);
    font-weight: var(--weight-semibold);
  }

  .panel {
    /* Fixed, above the status line: the line clips what it holds (its
       height is 22px, `StatusLine.svelte`). */
    position: fixed;
    bottom: calc(22px + var(--space-1));
    right: var(--space-3);
    z-index: 20;
    width: min(32rem, 90vw);
    max-height: 60vh;
    overflow: auto;
    padding: var(--space-3);
    font-size: var(--text-sm);
    white-space: normal;
    color: var(--text);
    background: var(--dialog);
    border: 1px solid var(--multi-send);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-small);
  }

  h3 {
    margin: 0 0 var(--space-1);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  .note {
    margin: 0 0 var(--space-2);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: grid;
    grid-template-columns: auto auto 1fr auto;
    gap: var(--space-2);
    align-items: center;
    padding: var(--space-1) 0;
    border-top: 1px solid var(--border);
  }

  .name {
    font-weight: var(--weight-medium);
  }

  .badge {
    padding: 0 var(--space-1-5);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--on-env-production);
    background: var(--env-production);
    border-radius: var(--radius-full);
  }

  .state {
    min-width: 0;
    color: var(--muted);
  }

  .state.bad {
    color: var(--warning);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    margin-top: var(--space-2);
  }
</style>
