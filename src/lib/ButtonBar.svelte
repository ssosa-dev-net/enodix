<script lang="ts">
  // The button bar (#107): the snippets the active session's host, folder or
  // platform pins, one click away under the terminals. It only lists and
  // reports a click: the window sends the snippet by the same function a
  // key bound to it calls, so a click takes the paste path (or the steps'
  // gates, and the production question) and adds no way to send of its own.
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import ChevronUp from "@lucide/svelte/icons/chevron-up";
  import { sessionButtons, snippetButtons, type HostButton } from "./workspace";
  import { buttonBar } from "./barHidden.svelte";
  import { inventory } from "./inventory.svelte";

  interface Props {
    /** Whose pins: a host of the open workspace, or a session of a session
     * window; null: no bar (nothing connected, or not an inventory host). */
    source: { host: string | null } | { session: number } | null;
    /** A button was clicked: send the snippet of this name. */
    onsend: (name: string) => void;
  }

  let { source, onsend }: Props = $props();

  let buttons = $state<HostButton[]>([]);

  $effect(() => {
    const wanted = source;
    // Any edit of the workspace can change the pins or the snippets.
    void inventory.workspace?.revision;
    if (wanted === null) {
      buttons = [];
      return;
    }
    let stale = false;
    const found =
      "session" in wanted
        ? sessionButtons(wanted.session)
        : snippetButtons(wanted.host);
    found.then(
      (list) => {
        if (!stale) buttons = list;
      },
      () => {
        // Never leave another host's buttons on screen.
        if (!stale) buttons = [];
      },
    );
    return () => {
      stale = true;
    };
  });

  function tip(button: HostButton): string {
    if (button.problem) return button.problem;
    const snippet = button.snippet;
    if (!snippet) return button.pin;
    if (snippet.steps !== null) {
      return snippet.steps === 1 ? "1 step" : `${snippet.steps} steps`;
    }
    return snippet.firstLine;
  }
</script>

{#if buttons.length > 0}
  {#if buttonBar.hidden}
    <div class="bar folded" data-button-bar-folded>
      <button
        type="button"
        class="toggle"
        data-button-bar-show
        title="Show the button bar"
        aria-label="Show the button bar"
        onclick={() => buttonBar.set(false)}
      >
        <ChevronUp size={12} aria-hidden="true" />
        Buttons
      </button>
    </div>
  {:else}
    <div
      class="bar"
      role="toolbar"
      aria-label="Snippet buttons"
      data-button-bar={buttons.length}
    >
      <div class="buttons">
        {#each buttons as button (button.pin)}
          {@const missing = button.snippet === null}
          <button
            type="button"
            class="button"
            data-button={button.pin}
            data-button-steps={button.snippet?.steps ?? undefined}
            data-button-source={button.source.kind}
            aria-disabled={missing || undefined}
            title={tip(button)}
            onclick={() => {
              if (button.snippet) onsend(button.snippet.name);
            }}
          >
            {button.snippet?.name ?? button.pin}
          </button>
        {/each}
      </div>
      <button
        type="button"
        class="toggle"
        data-button-bar-hide
        title="Hide the button bar in this window"
        aria-label="Hide the button bar"
        onclick={() => buttonBar.set(true)}
      >
        <ChevronDown size={12} aria-hidden="true" />
      </button>
    </div>
  {/if}
{/if}

<style>
  .bar {
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-3);
    background: var(--surface);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
    min-width: 0;
  }

  .folded {
    justify-content: flex-end;
    padding-block: 0;
  }

  .buttons {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
  }

  .button {
    height: var(--control-height-small);
    max-width: 220px;
    padding: 0 var(--space-2-5);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    background: var(--surface-raised);
    color: var(--text);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    font: inherit;
    cursor: pointer;
  }

  .button:hover {
    background: var(--selected);
  }

  .button:focus-visible,
  .toggle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .button[aria-disabled="true"] {
    color: var(--faint);
    border-style: dashed;
    cursor: not-allowed;
  }

  .button[aria-disabled="true"]:hover {
    background: var(--surface-raised);
  }

  .toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    flex: none;
    height: var(--control-height-small);
    padding: 0 var(--space-1-5);
    background: transparent;
    color: var(--muted);
    border: 0;
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-2xs);
    cursor: pointer;
  }

  .toggle:hover {
    color: var(--text);
    background: var(--selected);
  }
</style>
