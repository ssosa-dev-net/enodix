<script lang="ts">
  // The button bar (#107): the snippets the active session's host, folder or
  // platform pins, one click away under the terminals. It only lists and
  // reports a click: the window sends the snippet by the same function a
  // key bound to it calls, so a click takes the paste path (or the steps'
  // gates, and the production question) and adds no way to send of its own.
  import { NO_WORKSPACE } from "./madeFor";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import ChevronUp from "@lucide/svelte/icons/chevron-up";
  import {
    onWorkspaceChanged,
    sessionButtons,
    snippetButtons,
    type HostButton,
  } from "./workspace";
  import { inventory } from "./inventory.svelte";
  import { keyMark } from "./keys";

  interface Props {
    /** Whose pins: a host of the open workspace, or a session of a session
     * window; null: no bar (nothing connected, or not an inventory host). */
    source: { host: string | null } | { session: number } | null;
    /** A button was clicked: send the snippet of this name. Settles when
     * the send is over (or refused, or waits for the user's answer). */
    onsend: (name: string) => void | Promise<void>;
    /** After a send, on every path: hand the keys back to the terminal. */
    onkeys: (mark: number) => void;
    /** The bar is folded to a strip. */
    hidden: boolean;
    /** The user folds or unfolds the bar. */
    onhidden: (hidden: boolean) => void;
  }

  let { source, onsend, onkeys, hidden, onhidden }: Props = $props();

  let buttons = $state<HostButton[]>([]);
  /** Raised when the pins or snippets may have changed behind this window's
   * back: a window that never opened the workspace (a session window) is
   * not told by `inventory`. */
  let reload = $state(0);

  $effect(() => {
    const bump = () => (reload += 1);
    // Files changed on disk and the core reloaded the workspace; a window
    // that comes back to the front also asks again, for an edit made in
    // another window (that one sends no event).
    const listening = onWorkspaceChanged(bump);
    window.addEventListener("focus", bump);
    return () => {
      window.removeEventListener("focus", bump);
      void listening.then((unlisten) => unlisten());
    };
  });

  async function click(button: HostButton) {
    if (!button.snippet) return;
    // The keys go back only if the user has not moved them while the send
    // waited (#141: work that waits asks with a mark taken first).
    const mark = keyMark();
    try {
      await onsend(button.snippet.name);
    } catch {
      // The window reports its own failures; the keys go back all the same.
    }
    onkeys(mark);
  }

  /** The mouse leaves the keys where they were (the terminal), as the
   * pane's tools do (#94): a keyboard user can still Tab here. */
  function keepKeys(event: MouseEvent) {
    event.preventDefault();
  }

  $effect(() => {
    const wanted = source;
    // Any edit of the workspace can change the pins or the snippets.
    void inventory.workspace?.revision;
    const workspace = inventory.workspace?.root ?? NO_WORKSPACE;
    void reload;
    if (wanted === null) {
      buttons = [];
      return;
    }
    let stale = false;
    const found =
      "session" in wanted
        ? sessionButtons(wanted.session)
        : snippetButtons(workspace, wanted.host);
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
  {#if hidden}
    <div class="bar folded" data-button-bar-folded>
      <button
        type="button"
        class="toggle"
        data-button-bar-show
        title="Show the button bar"
        aria-label="Show the button bar"
        onmousedown={keepKeys}
        onclick={() => {
          onhidden(false);
          onkeys(keyMark());
        }}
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
            onmousedown={keepKeys}
            onclick={() => void click(button)}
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
        onmousedown={keepKeys}
        onclick={() => {
          onhidden(true);
          onkeys(keyMark());
        }}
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
